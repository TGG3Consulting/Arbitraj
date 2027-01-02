//! Файл: core/relay_part.rs
//! Что делает: решение 528 (живая PWT 20261215043458007PWT: на KuCoin глубины хватало на 3195.37 из 4233.93 PWT,
//! котировка полной продажи отброшена целиком → «здесь — нет котировки» → перегон на DEX «+42.07» при вложенных
//! 286.93) — продажа ДОСТУПНОЙ части здесь:
//! • here — глубина здесь F_h (исполнимое количество котировки площадки, вниз до шага пары; у биржи без правил пары
//!   — части нет, «не вслепую»; часть — пыль по правилам пары — части нет) и котировка продажи F_h кошельком сделки;
//! • scoped / qty — предел количества продажи этой сделки на время решения: котировка сделки (trade_ops::deal_quote)
//!   и ордер продажи (sell.rs) берут min(F_h, deal.qty). Решение 661: предел гаснет только после исполнения (у сделки
//!   прибавилась продажа), а не от изменения доли — доля уменьшилась: min(предел, доля), выросла: предел тот же; остаток
//!   идёт прежним путём (Partial, решение 177; у кнопки под пределом — снова оценка площадок). В продолжения продажи
//!   предел не переходит (outside, sell_loop.rs). deal.qty здесь не меняется: учёт только по факту биржи (И3).
//! • split — предел поставлен частью решения 661 («Продать и перегнать»): дешевле её нижней цены не продаём.
//! Без предела (scoped(None, …)) — поведение байт в байт прежнее.
//! Кто вызывает: core/relay.rs, core/manual_relay.rs (here, scoped); core/trade_ops.rs, core/sell.rs,
//! core/sell_turn_fresh.rs, core/sell_split.rs, core/sell_rest.rs (qty); core/sell_loop.rs (outside).
//! От чего зависит: шлюз (quote_fills), deep_book.rs (fill, решение 751), dex_account.rs, venue_ticker.rs, costs_quote.rs (floor_step), dust.rs
//! (below_order), sell_turn_fresh.rs (котировка-решение), tokio (task_local, как gateway/calc_meter.rs).
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;

use crate::core::types::{Cash, Side};
use crate::gateway::contract::VenueKind;

use super::deal::Deal;
use super::engine::{Core, lk, rd};

/// Доступная часть продажи здесь.
#[derive(Clone, PartialEq)]
pub struct Part {
    /// Количество части F_h (вниз до шага пары).
    pub qty: Decimal,
    /// Выручка продажи части чистыми (в единице учёта, как deal_quote → settled).
    pub net: Decimal,
    /// Средняя цена котировки части.
    pub avg: Decimal,
    /// Решение 770: часть в другой паре — сколько из `net` ещё вычесть на путь домой (types/trade.rs RawQuote.home). None — пара своя.
    pub home: Option<Decimal>,
}

impl std::fmt::Debug for Part {
    /// Часть в своей паре печатается, как до решения 770.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut x = f.debug_struct("Part");
        x.field("qty", &self.qty).field("net", &self.net).field("avg", &self.avg);
        if let Some(home) = &self.home {
            x.field("home", home);
        }
        x.finish()
    }
}

/// Предел продажи: сделка, сколько у неё было продаж на момент решения, предел, поставлен ли он частью решения 661.
#[derive(Debug, Clone, PartialEq)]
pub struct Cap {
    id: String,
    sells: usize,
    cap: Decimal,
    split: bool,
}

impl Cap {
    /// Предел части F_h. Ошибок нет.
    pub fn limit(&self) -> Decimal {
        self.cap
    }

    /// Предел части для сделки на момент решения. Принимает: сделку, количество части. Ошибок нет.
    pub fn of(deal: &Deal, cap: Decimal) -> Self {
        Cap {
            id: deal.id.clone(),
            sells: deal.sells.len(),
            cap,
            split: false,
        }
    }
}

tokio::task_local! {
    /// None — предел снят (outside).
    static CAP: Option<Cap>;
    /// Решение 770: тот, кто спрашивает котировку, умеет продать и часть (whole).
    static PARTS: ();
    /// Решение 770: сюда котировка продажи кладёт свою метку пути домой (marking).
    static MARK: Mark;
}

/// Метка последней котировки продажи: другая пара биржи — сколько из выручки ещё вычесть на путь домой (types/trade.rs RawQuote.home), своя — пусто. Нужна там, где от котировки остаётся одно число.
pub type Mark = Arc<Mutex<Option<Decimal>>>;

/// Место под метку. None — других пар у сделки нет или стоит замок: области не будет, путь прежний. Ошибок нет.
pub fn mark(core: &Core, deal: &Deal, locked: bool) -> Option<Mark> {
    let others = super::sell_pair::seconds(core, deal, &super::deal_cash::planned(deal), locked);
    (!others.is_empty()).then(Mark::default)
}

/// Работа, чьи котировки пишут метку в `mark`; None — та же работа, без области. Ошибок нет.
pub fn marking<'a, T: 'a>(mark: &Option<Mark>, work: Pin<Box<dyn Future<Output = T> + Send + 'a>>) -> Pin<Box<dyn Future<Output = T> + Send + 'a>> {
    match mark {
        Some(mark) => Box::pin(MARK.scope(mark.clone(), work)),
        None => work,
    }
}

/// Котировка продажи выбрана: её метка — в область, если её поставили. Ошибок нет.
pub(super) fn note(home: Option<Decimal>) {
    let _ = MARK.try_with(|x| *lk(x) = home);
}

/// Что записала последняя котировка под областью. Ошибок нет.
pub fn noted(mark: &Option<Mark>) -> Option<Decimal> {
    mark.as_ref().and_then(|x| *lk(x))
}

/// Котировка всего количества для того, кто, не получив её, возьмёт часть (here): «Перегон» и «Продать и перегнать». Только у него «не хватило» может значить «частями выгоднее» (sell_pair.rs). Ошибок нет.
pub async fn with_parts<F: Future>(work: F) -> F::Output {
    PARTS.scope((), work).await
}

/// Котировка-решение «Перегона» (sell_turn_fresh.rs once) — с частями. Коробка собирается здесь, вне кадра вызывающего. Ошибки: как у once.
#[inline(never)]
pub(super) fn whole<'a>(core: &'a Core, deal: &'a Deal) -> super::sell_for::Ask<'a> {
    Box::pin(with_parts(Box::pin(super::sell_turn_fresh::once(core, deal))))
}

/// Умеет ли спрашивающий продать часть. Ошибок нет.
pub(super) fn parts() -> bool {
    PARTS.try_with(|_| ()).is_ok()
}

/// Глубина здесь меньше количества сделки — часть и её котировка. Принимает: ядро, сделку. Возвращает: Part; None —
/// глубины хватает на всё, глубины нет, нет правил пары биржи, часть — пыль, котировки части нет. Ошибок нет.
pub fn here<'a>(
    core: &'a Core,
    deal: &'a Deal,
) -> Pin<Box<dyn Future<Output = Option<Part>> + Send + 'a>> {
    // Будущее в куче, собирается вне кадра вызывающего (стек CI core_manual_sell_235).
    here_as(core, deal, super::cash_route::LOCKED)
}

/// Решение 528 (Б1): «здесь» на количестве s — котировка продажи s кошельком сделки (непроданное = 0). Принимает:
/// ядро, сделку, s, стоит ли замок обменов. Возвращает: выручку чистыми; None — котировки нет. Ошибок нет.
pub async fn quote_at(core: &Core, deal: &Deal, s: Decimal, locked: bool) -> Option<Decimal> {
    let mut part = deal.clone();
    part.qty = s;
    let raw = Box::pin(super::sell_turn_fresh::once_as(core, &part, locked)).await;
    Box::pin(super::sell_turn_fresh::settled(core, &part, raw))
        .await
        .ok()
        .map(|(net, _, _)| net)
}

/// Решение 770 (Д12): глубины своей пары на всё нет, а монету биржа берёт и в других: часть — в той паре, где её хватает на большее. Остальное — следующим кругом, выбор заново. Принимает: ядро,
/// сделку, свою пару, другие. Ошибок нет.
async fn here_of(core: &Core, deal: &Deal, own: Cash, others: Vec<Cash>) -> Option<Part> {
    let (v, a) = (&deal.at, deal.held_asset());
    let ticker = super::venue_ticker::ticker_on(core, a, v);
    let mut best: Option<Part> = None;
    for (i, cash) in std::iter::once(own.clone()).chain(others).enumerate() {
        let fill = if i == 0 {
            let gw = core.inner.deps.gw.get(v).await.ok()?;
            let on = super::venue_ticker::on_venue(core, a, v);
            let fill = super::ask::Ask::of_coin(gw.as_ref(), on, &cash, None).fillable(Side::Sell, deal.qty).await.unwrap_or_default();
            super::deep_book_rule::for_deal(deal, super::deep_book::fill(core, v, a, &cash, deal.qty, fill)).await
        } else {
            super::sell_pair::frame(core, deal, &cash).and_then(|x| x.own().map(super::deep_book_rows::coins)).unwrap_or_default()
        };
        // На всё хватает — это не часть: такую пару взяла бы и котировка всего количества.
        if fill >= deal.qty || fill <= Decimal::ZERO {
            continue;
        }
        let Some(pair) = crate::market_rd!(core.inner.market).pair(v, &ticker, &cash).cloned() else { continue };
        let qty = super::costs_quote::floor_step(fill, Some(&pair));
        if qty <= Decimal::ZERO {
            continue;
        }
        let mut part = deal.clone();
        part.qty = qty;
        let raw = if i == 0 {
            Box::pin(super::sell_turn_fresh::once(core, &part)).await
        } else {
            let Some((net, q, book)) = super::sell_pair::second(core, &part, &cash) else { continue };
            let Some((net, q)) = super::sell_pair::even(core, &part, &own, q, net) else { continue };
            Ok((net, q, book))
        };
        let Ok((net, q, _)) = Box::pin(super::sell_turn_fresh::settled(core, &part, raw)).await else { continue };
        if !super::dust::below_order(&pair, qty, q.own_price().get()) && best.as_ref().is_none_or(|x| net > x.net) {
            best = Some(Part { qty, net, avg: q.avg_price, home: q.raw.as_ref().and_then(|r| r.home) });
        }
    }
    best
}

/// То же, что here; `locked` — стоит ли замок обменов. Выбор — до коробки: своего кадра на пути продажи у него нет. Ошибок нет.
pub fn here_as<'a>(core: &'a Core, deal: &'a Deal, locked: bool) -> Pin<Box<dyn Future<Output = Option<Part>> + Send + 'a>> {
    let own = super::deal_cash::planned(deal);
    let others = super::sell_pair::seconds(core, deal, &own, locked);
    if others.is_empty() { Box::pin(here_in(core, deal)) } else { Box::pin(here_of(core, deal, own, others)) }
}

/// Тело here. Принимает и возвращает: как here. Ошибок нет.
async fn here_in(core: &Core, deal: &Deal) -> Option<Part> {
    let (v, a) = (&deal.at, deal.held_asset());
    let acc = super::dex_account::of(core, deal).ok()?;
    let gw = core.inner.deps.gw.get_as(v, acc.as_ref()).await.ok()?;
    let on = super::venue_ticker::on_venue(core, a, v);
    // Решение 770: глубина, стакан и правила — той пары, за которую сделка продаёт.
    let cash = super::deal_cash::sold_at(deal);
    let fill = super::ask::Ask::of_coin(gw.as_ref(), on, &cash, None).fillable(Side::Sell, deal.qty).await.ok()?;
    // Решение 751: у биржи — глубина лучшего стакана (не хватило и в самом полном — часть по нему, не по обычному).
    let fill = super::deep_book_rule::for_deal(deal, super::deep_book::fill(core, v, a, &cash, deal.qty, fill)).await;
    if fill >= deal.qty || fill <= Decimal::ZERO {
        return None;
    }
    let cex = rd(&core.inner.kinds)
        .iter()
        .any(|(id, k)| id == v && *k == VenueKind::Cex);
    let ticker = super::venue_ticker::ticker_on(core, a, v);
    let pair = crate::market_rd!(core.inner.market)
        .pair(v, &ticker, &cash)
        .cloned();
    if cex && pair.is_none() {
        return None;
    }
    let qty = super::costs_quote::floor_step(fill, pair.as_ref());
    if qty <= Decimal::ZERO {
        return None;
    }
    let mut part = deal.clone();
    part.qty = qty;
    let raw = Box::pin(super::sell_turn_fresh::once(core, &part)).await;
    let (net, q, _) = Box::pin(super::sell_turn_fresh::settled(core, &part, raw))
        .await
        .ok()?;
    if pair
        .as_ref()
        .is_some_and(|p| super::dust::below_order(p, qty, q.own_price().get()))
    {
        return None;
    }
    Some(Part {
        qty,
        net,
        avg: q.avg_price,
        home: None,
    })
}

/// Выполнить работу с пределом продажи сделки (None — без предела, как раньше). Принимает: предел (Cap::of), работу.
/// Возвращает: её результат. Ошибок нет.
pub async fn scoped<F: Future>(cap: Option<Cap>, work: F) -> F::Output {
    match cap {
        Some(c) => CAP.scope(Some(c), work).await,
        None => work.await,
    }
}

/// Что делает: решение 661 (Б1) — продолжение продажи без предела части: он действует от котировки до учёта одного
/// ордера. Принимает: продолжение в куче. Возвращает: его же без предела. Ошибок нет.
pub fn outside(
    job: Pin<Box<dyn Future<Output = ()> + Send>>,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(CAP.scope(None, job))
}

/// Продажа кнопкой (sell::market, BUTTON) под пределом части — будущее в куче, собирается вне кадра вызывающего (стек
/// CI core_manual_sell_235). Принимает: ядро, сделку, предел, часть ли это решения 661 (хвост — на оценку площадок).
/// Возвращает: будущее продажи. Ошибок нет.
pub fn market(
    core: &Core,
    deal: Deal,
    cap: Decimal,
    split: bool,
) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
    let c = Cap {
        split,
        ..Cap::of(&deal, cap)
    };
    Box::pin(scoped(
        Some(c),
        super::sell::market(core, deal, super::sell::BUTTON),
    ))
}

/// Предел, который сейчас действует для сделки: её, и после решения она ещё не продавала. None — предела нет.
fn active(deal: &Deal) -> Option<Cap> {
    CAP.try_with(|c| {
        c.as_ref()
            .filter(|c| c.id == deal.id && c.sells == deal.sells.len())
            .cloned()
    })
    .ok()
    .flatten()
}

/// Действует ли предел части. Принимает: сделку. Ошибок нет.
pub fn capped(deal: &Deal) -> bool {
    active(deal).is_some()
}

/// Действует ли предел, поставленный частью решения 661. Принимает: сделку. Ошибок нет.
pub fn split(deal: &Deal) -> bool {
    active(deal).is_some_and(|c| c.split)
}

/// Количество продажи сделки: min(предел части, deal.qty), пока предел действует (active); иначе deal.qty. Принимает:
/// сделку. Ошибок нет.
pub fn qty(deal: &Deal) -> Decimal {
    active(deal).map_or(deal.qty, |c| c.cap.min(deal.qty))
}
