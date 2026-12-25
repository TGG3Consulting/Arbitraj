//! Файл: core/closed_term.rs
//! Что делает: решение 670 — «Ожидание» застрявшей монеты продолжается после невхода закрытой продажи «стало выгодно» с ПЕРВОНАЧАЛЬНЫМ
//! сроком. stuck.rs handle начал бы stuck.wait_ms заново, и монета, которая то выгодна, то нет, не дождалась бы его никогда.
//! - left — до какого момента ждать: время входа в режим (строка хронологии stuck.rs) + stuck.wait_ms;
//! - go_on — те же шаги и правила, что stuck.rs wait: стало выгодно — продажа под ходом очереди; срок вышел — по рынку. Первая проверка
//!   — сразу, не дожидаясь тика: монета только что была выгодна.
//!
//! Кто вызывает: core/closed_wait.rs sale. От чего зависит: stuck.rs (sold_by_market), stuck_lag.rs, stuck_quote.rs, sell_turn_fresh.rs,
//! sell_here_ok.rs, sell_rest.rs, remain_fact.rs, ledger.rs, closed_wait.rs (STUCK). Настройки: stuck.mode, stuck.wait_ms.

use std::time::Duration;

use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::settings::read::At;

use super::closed_wait::STUCK;
use super::deal::{Deal, Step};
use super::engine::Core;
use super::remeasure::{Guard, PROFITABLE, PROFITABLE_OPEN};
use super::sell_here_ok::{Cond, HereOk, How, Note, try_sell_if};
use super::sell_range::Rule;
use super::stuck_lag::Ticks;
use super::stuck_quote as q;

/// Продажа «стало выгодно» — как в stuck.rs wait.
const NOW: How = How {
    cond: Cond::Profitable,
    guard: PROFITABLE,
    rule: Rule::MaxLoss(Decimal::ZERO),
    note: Note::None,
    kind: "core.stuck",
};

/// Продажа по истечении срока, если выгодно, — как в stuck.rs wait.
const LAST: How = How {
    cond: Cond::Profitable,
    guard: PROFITABLE_OPEN,
    rule: Rule::NoThreshold,
    note: Note::ProfitHere,
    kind: "core.stuck",
};

/// Сколько ещё ждать. Принимает: ядро, сделку, порог не вошедшей продажи. Возвращает: (до какого момента, stuck.wait_ms); None — это не
/// продажа «Ожидания: стало выгодно», режим сменили или он ещё не начинался. Ошибок нет.
pub fn left(core: &Core, deal: &Deal, g: Guard) -> Option<(Instant, u64)> {
    let s = &core.inner.deps.settings;
    if deal.step != Step::Stuck || g != PROFITABLE || s.text("stuck.mode", At::default()).ok()? != "wait" {
        return None;
    }
    let ms = s.integer("stuck.wait_ms", At::default()).ok()?;
    let (began, _) = deal.timeline.iter().rev().find(|(_, t)| t.starts_with(STUCK)).filter(|(_, t)| t.ends_with("режим wait"))?;
    let gone = (chrono::Utc::now() - *began).to_std().unwrap_or_default();
    Some((Instant::now() + Duration::from_millis(ms).saturating_sub(gone), ms))
}

/// Продолжает «Ожидание» до `until` (см. шапку). Принимает: ядро, сделку, итог left. Ошибок нет: не задана настройка котировки — сделка
/// остановлена, как в stuck.rs.
pub async fn go_on(core: &Core, mut deal: Deal, (until, ms): (Instant, u64)) {
    if !Box::pin(super::remain_fact::reconcile(core, &mut deal)).await {
        return;
    }
    deal.fact_fresh = None;
    // Как stuck.rs handle_as_is: ожидание долгое, перезапуск не должен потерять хронологию и затраты невошедшей продажи.
    super::ledger::save(core, &deal).await;
    let (mut ticks, mut first) = (Ticks::new(core), true);
    loop {
        let raw = Box::pin(super::sell_turn_fresh::once(core, &deal)).await;
        match Box::pin(super::sell_turn_fresh::settled(core, &deal, raw)).await {
            Ok((v, _, _)) if super::sell::profitable(&deal, v) && super::sell_rest::ok(core, &deal, deal.qty, v) => {
                match Box::pin(try_sell_if(core, deal, "ожидание: стало выгодно", NOW)).await {
                    HereOk::NotNow(d, _) => deal = *d,
                    HereOk::Sold | HereOk::Gone => return,
                }
            }
            Ok(_) => {}
            Err(e) if q::not_configured(&e) => return q::halt_not_configured(core, deal, &e).await,
            Err(e) => q::no_quote_once(core, &deal, &e, &mut first).await,
        }
        if !ticks.next(core, &deal, Some(until)).await {
            break;
        }
    }
    let why = format!("ждали {ms} мс — выгодно не стало");
    if let HereOk::NotNow(d, _) = Box::pin(try_sell_if(core, deal, &why, LAST)).await {
        Box::pin(super::stuck::sold_by_market(core, *d, &why, PROFITABLE_OPEN)).await;
    }
}
