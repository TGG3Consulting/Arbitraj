//! Файл: core/manual_own/late_ask.rs
//! Что делает: решение 587 (критика реализации, В2, вариант А судьи) — «Продано вручную» у сделки, чья продажа ботом
//! кончилась «исход неизвестен»: перед закрытием бот один раз спрашивает площадку, чем кончилась его продажа.
//! - на время вопроса монета занята и шаг сделки Selling (claim.rs) — вторая кнопка и второй ввод получают отказ;
//! - срок ответа — risk.outcome_poll_s площадки; дольше бот не ждёт, поздний ответ некому записать (запрос брошен);
//! - продано всё (или остаток — пыль): сделка закрывается обычным путём sell::filled, ввод не нужен и не записан; закрытие —
//!   в базе раньше перегона и ответа (Deal.late_sold);
//! - продано частично: продажа записана, у человека новый остаток — сумму он вводит снова;
//! - окончательный отказ площадки (или исполнено 0): отметка снята, ввод идёт дальше;
//! - не найдена, нет ответа, площадка не умеет: ввод идёт дальше, тексты говорят «исход не выяснен» (sold_text.rs).
//!
//! Найденное пишется одной записью вместе со снятием отметки и вопроса: повторное нажатие и перезапуск второй раз её не
//! запишут. Исход, который выяснился после закрытия, бот не отслеживает.
//! Кто вызывает: sold.rs.
//! От чего зависит: late_sale.rs, claim.rs, outcome_resolve.rs (cfg, definitive), dex_account.rs, sell.rs (filled),
//! fills.rs, deal_gas.rs, dust.rs, daily.rs, ledger.rs, coin_ride.rs, manual_wait.rs.
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s (по площадке; не заданы — вопроса нет).

use rust_decimal::Decimal;

use crate::core::coin_key::CoinKey;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::types::{CostKind, TradeResult};
use crate::core::{coin_ride, deal_gas, dust, outcome_resolve};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::urgency::{Urgency, scope};
use crate::notify::human as hu;

use super::late_sale::Query;

/// Причина закрытия найденной продажи (хронология, sell::filled).
pub const WHY: &str = "исход продажи выяснен при вводе «Продано вручную»";

/// Что дальше с вводом человека.
pub enum Next {
    /// Закрывать вводом; строка для хронологии — чем кончился вопрос (None — спрашивать было нечего).
    Input(Option<String>),
    /// Ответ кнопке: ввод не записан.
    Done(Result<String, String>),
}

/// Монета и шаг Selling на время вопроса; при любом выходе (и если задачу бросили) шаг снова «остановлена», монета свободна.
struct Seat {
    core: Core,
    key: CoinKey,
    id: String,
    asking: bool,
}

impl Drop for Seat {
    fn drop(&mut self) {
        if self.asking && let Some(d) = lk(&self.core.inner.deals).get_mut(&self.id)
            && d.step == Step::Selling
        {
            d.step = Step::Halted;
        }
        coin_ride::free_active(&self.core, &self.key);
    }
}

/// Что ответила площадка.
enum Said {
    Sold(Box<TradeResult>),
    /// Окончательно не исполнено; факт отказа — если был ошибкой.
    Nothing(Option<GatewayError>),
    Unknown(String),
}

/// Спросить площадку, если есть о чём. Принимает: ядро, снимок сделки (claim::look, количество — с «не присвоено»).
/// Возвращает: Next. Ошибок нет: отказы — в Next::Done.
pub async fn first(core: &Core, snap: &Deal) -> Next {
    // Продажа, о которой запись, была там же, где монеты сейчас: иначе ответ другой площадки не про этот остаток.
    let ready = |q: &Query| snap.step == Step::Halted && snap.sale_unsure && q.req.venue == snap.at;
    let (Some(q), Some(cfg)) = (snap.unsure_ask.clone().filter(|q| ready(q.as_ref())), outcome_resolve::cfg(core, &snap.at)) else {
        return Next::Input(None);
    };
    let (key, ticker) = (CoinKey::of(snap.held_asset()), &snap.direction.asset.ticker);
    if !coin_ride::take(core, &key) {
        let old = format!("по монете {ticker} идёт другая сделка — продайте после её окончания");
        return Next::Done(crate::core::manual_wait::defer(core, &key, ticker, old));
    }
    let mut seat = Seat { core: core.clone(), key, id: snap.id.clone(), asking: false };
    let mut deal = match super::claim::take(core, &snap.id, snap.qty, super::claim::Asked::OwnSale) {
        Ok(d) => d,
        Err(e) => return Next::Done(Err(e)),
    };
    seat.asking = true;
    let (at, u) = (hu::venue(&deal.at.0), crate::core::quote_unit::of(core, &deal.at));
    let said = ask(core, &deal, &q, cfg.every).await;
    // Пока площадка отвечала, запись могли дополнить (итог дня, строка хронологии) — дальше по свежей, а не по копии.
    if let Some(d) = lk(&core.inner.deals).get(&snap.id) {
        deal = d.clone();
    }
    match said {
        Said::Unknown(why) => Next::Input(Some(format!("{at}: исход продажи бота спрошен ещё раз — не выяснен ({why})"))),
        Said::Nothing(e) => {
            if let Some(tx) = e.as_ref().and_then(|e| e.tx.as_ref()).filter(|_| !q.gas_counted) {
                charge(core, &mut deal, deal_gas::of_failed_tx(tx, "обмена", CostKind::Gas)).await;
            }
            let why = e.map_or("исполнено 0".to_string(), |e| e.message);
            settled(core, &mut deal, &format!("{at}: продажа бота не исполнилась ({why}) — исход выяснен при вводе")).await;
            Next::Input(None)
        }
        Said::Sold(r) if deal.sells.iter().any(|s| s.venue_ref == r.venue_ref) => {
            settled(core, &mut deal, &format!("{at}: продажа {} уже в учёте — исход выяснен при вводе", r.venue_ref)).await;
            Next::Input(None)
        }
        Said::Sold(r) => {
            charge(core, &mut deal, deal_gas::of_filled(&r)).await;
            let (n, x) = (r.filled_qty.normalize(), hu::amount(r.filled_qty * r.avg_price, &u));
            deal.note(format!("{WHY}: {at} — {} по {} ({})", r.filled_qty, r.avg_price, r.venue_ref));
            let (left, on) = (deal.qty - r.filled_qty, crate::core::venue_ticker::ticker_on(core, &deal.direction.asset, &deal.at));
            if left <= Decimal::ZERO || dust::is_dust(core, &deal.at, &on, &crate::core::types::Cash::Base, left, r.avg_price) {
                let text = format!("Сделка {}: бот продал всё сам — {n} {ticker} на {x}. Ваш ввод не нужен и не записан", deal.id);
                return Next::Done(Ok(whole(core, deal, *r, seat, text).await));
            }
            crate::core::fills::trade(core, &mut deal, &r).await;
            deal.sells.push(*r);
            let m = super::claim::coins(&deal).normalize();
            settled(core, &mut deal, &format!("Бот продал {n} {ticker} на {x}; остаток {m} {ticker} — у человека, ввод не записан")).await;
            Next::Done(Err(format!("Бот продал {n} {ticker} на {x} — выяснено сейчас. Ваш остаток {m} {ticker}: введите сумму снова, только за него")))
        }
    }
}

/// Один вопрос площадке кошельком сделки, не дольше `every`. Принимает: ядро, сделку, запись о продаже, срок. Ошибок нет.
async fn ask(core: &Core, deal: &Deal, q: &Query, every: std::time::Duration) -> Said {
    let call = async {
        let x = crate::core::dex_account::venue_of(core, deal, &deal.at).await;
        let x = x.map_err(|e| GatewayError::new(ErrorCode::VenueNotConnected, Some(deal.at.clone()), e))?;
        x.resolve_trade(q.req.clone(), &q.pending).await
    };
    match tokio::time::timeout(every, Box::pin(scope(Urgency::Trade, call))).await {
        Ok(Ok(Some(r))) if r.filled_qty > Decimal::ZERO => Said::Sold(Box::new(r)),
        Ok(Ok(Some(_))) => Said::Nothing(None),
        Ok(Ok(None)) => Said::Unknown("площадка продажу не нашла".into()),
        Ok(Err(e)) if outcome_resolve::definitive(&e) => Said::Nothing(Some(e)),
        Ok(Err(e)) => Said::Unknown(e.message),
        Err(_) => Said::Unknown(format!("нет ответа за {} с, risk.outcome_poll_s", every.as_secs())),
    }
}

/// Газ сверх газа самого обмена — в затраты сделки. Ошибок нет.
async fn charge(core: &Core, deal: &mut Deal, mut list: Vec<deal_gas::Wasted>) {
    let at = deal.at.clone();
    Box::pin(deal_gas::charge(core, deal, &at, &mut list)).await;
}

/// Исход известен, монеты остались: отметка и вопрос сняты, сделка снова остановлена, оценка дня — по новому остатку; одной
/// записью. Принимает: ядро, сделку, строку хронологии. Ошибок нет.
async fn settled(core: &Core, deal: &mut Deal, text: &str) {
    deal.sale_unsure = false;
    deal.step = Step::Halted;
    deal.note(text);
    let trip = Box::pin(crate::core::daily::provisional(core, deal)).await;
    Box::pin(crate::core::ledger::save(core, deal)).await;
    crate::core::daily_commit::announce(core, &trip).await;
}

/// Бот продал всё: обычное закрытие найденной продажи — отдельной задачей (оборванный запрос экрана её не прервёт). Остаток
/// «не присвоено» закрывается дольше — ответ не ждёт. Принимает: ядро, сделку, продажу, монету, текст. Возвращает: ответ.
async fn whole(core: &Core, mut deal: Deal, r: TradeResult, mut seat: Seat, text: String) -> String {
    let (c, id) = (core.clone(), deal.id.clone());
    let rest = crate::core::credit_fact::rest(&deal).is_some();
    deal.late_sold = true;
    let job = tokio::spawn(async move {
        seat.asking = false;
        Box::pin(crate::core::sell::filled(&c, deal, r, WHY)).await;
        drop(seat);
    });
    if rest || job.await.is_err() {
        return format!("{text}. Закрытие идёт — см. хронологию сделки");
    }
    let now = lk(&core.inner.deals).get(&id).map(|d| (d.step, d.at.clone()));
    let Some((Step::Closed, at)) = now else {
        return format!("{text}. Сделка не закрыта — см. её хронологию");
    };
    // Ответ — только после записи: не записалась — перегона не было (human_sale.rs ready), человек узнаёт об этом.
    let saved = super::human_sale::confirm(core, &id).await;
    let warn = saved.err().map(|why| format!("Внимание: {why}. ")).unwrap_or_default();
    let u = crate::core::quote_unit::of(core, &at);
    let parts = lk(&core.inner.deals).get(&id).map(|d| super::sold_back::states(d, &u)).unwrap_or_default();
    format!("{text}. Сделка закрыта. {warn}{parts}").trim_end().to_string()
}
