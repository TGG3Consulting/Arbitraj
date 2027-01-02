//! Файл: core/sell_band.rs
//! Что делает: решение 521 (Тигран 13.12.2026) — проверка ценового коридора продажи биржи ТОЛЬКО в ручных кнопках
//! продажи, по нажатию человека, ДО запуска существующей продажи: «Продать сейчас» по алерту (manual.rs sell_now) и
//! остановленной сделки (manual_halted.rs sell_halted), «Продать» в «Балансах» (balance_sell.rs), «Продать на текущем
//! месте» из «Запроса цены» (sale_price.rs). Путь сделки (trade_seen, trade_ops.rs, sell.rs, sell_range*, stuck*,
//! relay*, вход, предпроверка, затраты) не меняется и сюда не ходит.
//! Как: коридор продажи биржи (контракт sell_band) + свежий стакан ордера (exec_book.rs). Цена, нужная кнопке на всё
//! количество (последний нужный уровень bid), ниже нижней границы лимитной продажи — ордер точно не пройдёт: кнопка
//! ордер НЕ отправляет, ответ — «Коридор цены биржи: …» (граница, опора, лучший покупатель) и кнопки «Продать по рынку»,
//! «Лучшая цена» (sell_band_cmd.rs); остальные кнопки записи — как сейчас (запись остаётся на прежнем шаге).
//! Коридор не прочитан (биржа не описывает, ошибка) или стакан не получен — кнопка продаёт как раньше, строка в журнал.
//! Известное ограничение (факт): между проверкой и ордером цена может уйти за коридор — отказ биржи разбирает
//! существующий код (решение 268), как сейчас.
//! «Продать по рынку» после подтверждения запускает ту же исходную кнопку с пропуском проверки (bypass — одно
//! нажатие, под замком).
//! Кто вызывает: manual.rs, manual_halted.rs, balance_sell.rs, sale_price.rs (только они), sell_band_cmd.rs.
//! От чего зависит: gateway/sell_band.rs (контракт sell_band), deep_book.rs (решение 751), exec_book.rs, sell_band_walk.rs, trade_ops.rs (kind).
//! Настройки: нет своих.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;

use crate::core::types::{Asset, ManualAction, Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::sell_band::SellBand;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::Core;
use super::sell_band_walk as walk;

/// Начало ответа «ордер не пройдёт коридор» (по нему Telegram и интерфейс показывают кнопки решения 521).
pub const BLOCK: &str = "Коридор цены биржи";

/// Остановленная кнопка: что продавали и чем (для «Лучшая цена» и «Продать по рынку»).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Block {
    /// Ключ: id сделки или «bal:<биржа>:<счёт>:<монета>».
    pub key: String,
    pub venue: VenueId,
    #[serde(skip)]
    pub asset: Asset,
    pub ticker: String,
    pub qty: Decimal,
    /// Граница лимитной продажи, нужная цена и лучший покупатель на момент нажатия.
    pub floor: Decimal,
    pub need: Option<Decimal>,
    pub best: Option<Decimal>,
    pub note: String,
    /// Текст ответа кнопке.
    pub text: String,
    /// Исходная кнопка (повторяется после «Да» на «Продать по рынку»).
    #[serde(skip)]
    pub origin: ManualAction,
    /// Сделка (для % убытка); «Балансы» — None.
    #[serde(skip)]
    pub deal: Option<Deal>,
}

static BLOCKS: LazyLock<Mutex<HashMap<String, Block>>> = LazyLock::new(Default::default);
static BYPASS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Остановленная кнопка по ключу. Ошибок нет.
pub fn block(key: &str) -> Option<Block> {
    lock(&BLOCKS).get(key).cloned()
}

/// Все остановленные кнопки (окно интерфейса). Ошибок нет.
pub fn all() -> Vec<Block> {
    lock(&BLOCKS).values().cloned().collect()
}

/// Снять остановку ключа и разрешить ОДИН проход исходной кнопки без проверки (после «Да» на «Продать по рынку»).
/// Возвращает: снятая остановка (None — её уже нет: второе «Да» ничего не делает). Ошибок нет.
pub fn release(key: &str) -> Option<Block> {
    let mut b = lock(&BLOCKS);
    let got = b.remove(key)?;
    lock(&BYPASS).insert(key.to_string());
    Some(got)
}

/// Ключ «Продать» в «Балансах». Ошибок нет.
pub fn balance_key(v: &VenueId, account: &str, ticker: &str) -> String {
    format!("bal:{}:{account}:{ticker}", v.0)
}

/// Ключ остановки по исходной кнопке (Telegram — к какому ответу кнопки решения 521). Ошибок нет.
pub fn key_of(core: &Core, a: &ManualAction) -> Option<String> {
    let k = match a {
        ManualAction::SellNow { alert_id, .. } => {
            super::engine::lk(&core.inner.alerts).get(alert_id).map(|(_, d)| d.id.clone())?
        }
        ManualAction::SellHalted { deal_id, .. } | ManualAction::PartialSell { deal_id } => deal_id.clone(),
        ManualAction::SellBalance { venue, account, asset } => {
            balance_key(&VenueId(venue.clone()), account, asset)
        }
        ManualAction::QuotedSale { record, .. } => super::sale_price::record_deal(core, record)?.id,
        ManualAction::SellBandBest { key }
        | ManualAction::SellBandMarket { key }
        | ManualAction::SellBandConfirm { key } => key.clone(),
        _ => return None,
    };
    lock(&BLOCKS).contains_key(&k).then_some(k)
}

/// Что делает: проверка кнопки (шапка). Принимает: ядро, ключ, (площадка, монета ядра, количество), исходную кнопку,
/// сделку (None — «Балансы»). Возвращает: Ok — продавать как раньше; Err(текст «Коридор цены биржи: …») — ордер не
/// отправлять. Ошибок чтения нет: не прочитано — Ok и строка в журнал core.sell_band.
pub async fn check(
    core: &Core,
    key: &str,
    (v, a, qty): (&VenueId, &Asset, Decimal),
    origin: &ManualAction,
    deal: Option<&Deal>,
) -> Result<(), String> {
    if lock(&BYPASS).remove(key) {
        return Ok(());
    }
    if super::trade_ops::kind(core, v) != Ok(VenueKind::Cex) || qty <= Decimal::ZERO {
        return Ok(());
    }
    // Решение 770: коридор и стакан — той пары, за которую продаст сделка; у «Балансов» — основной.
    let cash = deal.map_or(crate::core::types::Cash::Base, super::deal_cash::sold_at);
    let (band, book) = match read(core, v, a, &cash, qty).await {
        Ok(Some(x)) => x,
        Ok(None) => return Ok(()),
        Err(e) => {
            log(core, v, &format!("{key}: коридор продажи {} не прочитан ({e}) — кнопка продаёт как раньше", a.ticker)).await;
            return Ok(());
        }
    };
    let best = walk::best(&book);
    let w = walk::walk(&book, qty, None);
    let Some(floor) = band.limit_floor(best) else {
        return Ok(());
    };
    if w.need.is_none_or(|n| n >= floor) {
        return Ok(());
    }
    let p = |x: Option<Decimal>| x.map_or("—".into(), |x| x.normalize().to_string());
    // Решение 770: у сделки со снимком валют — с валютой цены.
    let cur = deal.and_then(|d| super::deal_cash::name(d, v, &cash)).map_or(String::new(), |c| format!(" {c}"));
    let text = format!(
        "{BLOCK}: {} {qty} {} по цене до {}{cur} не пройдёт — граница продажи {}{cur} ({}); лучший покупатель {}. Ордер не отправлен. Кнопки: «Продать по рынку», «Лучшая цена», «Продано вручную», «Беру на себя».",
        v.0, a.ticker, p(w.need), floor.normalize(), band.note, p(best)
    );
    let b = Block {
        key: key.to_string(),
        venue: v.clone(),
        asset: a.clone(),
        ticker: a.ticker.clone(),
        qty,
        floor,
        need: w.need,
        best,
        note: band.note,
        text: text.clone(),
        origin: origin.clone(),
        deal: deal.cloned(),
    };
    lock(&BLOCKS).insert(key.to_string(), b);
    log(core, v, &text).await;
    Err(text)
}

/// Коридор продажи и свежие bids (от лучшей цены к худшей).
pub type Read = (SellBand, Vec<crate::core::types::PriceLevel>);

/// Что делает: коридор продажи и свежие bids; решение 751 — на `qty` монет: обычного стакана не хватило — самый полный (иначе
/// «нужная цена» — последняя видимая строка, а не последняя нужная). Возвращает: None — коридор не действует. Ошибки: текст (коридор или
/// стакан не прочитаны).
pub async fn read(core: &Core, v: &VenueId, a: &Asset, cash: &crate::core::types::Cash, qty: Decimal) -> Result<Option<Read>, String> {
    let gw = core.inner.deps.gw.get(v).await.map_err(|e| e.message)?;
    let on = super::venue_ticker::on_venue(core, a, v);
    let ask = super::ask::Ask::of_coin(gw.as_ref(), on, cash, None);
    let Some(band) = ask.floor_of().await.map_err(|e| e.message)? else {
        return Ok(None);
    };
    let book = super::deep_book::book(core, v, a, cash, qty).await.map_err(|e| e.to_string())?;
    let bids = book.snap.own().map(|b| b.rows(Side::Sell).to_vec()).unwrap_or_default();
    Ok(Some((band, bids)))
}

/// Строка журнала core.sell_band. Ошибок нет.
pub async fn log(core: &Core, v: &VenueId, text: &str) {
    core.inner.deps.log(Level::Info, "core.sell_band", Some(&v.0), text, None).await;
}
