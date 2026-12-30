//! Файл: core/closed_late.rs
//! Что делает: решение 670 — закрытая продажа, признанная невошедшей, вошла после перестройки цепи, а сделка ещё открыта: монет на кошельке
//! меньше учёта. Без этого сверка остатка закрыла бы сделку как пустую, без выручки. Прежние попытки (gateway/closed_past.rs) по
//! очереди спрашиваются у адаптера; вошедшая засчитывается той же функцией, что живая продажа (sell::filled).
//! Попыток не было (другие сети, обычные продажи) — ни одного запроса. Засчитанная любым путём — эта сверка, выяснение исхода, перезапуск,
//! живая продажа — больше не прежняя: все они проходят через fills.rs trade (credited).
//! Кто вызывает: core/remain_fact.rs (монет меньше учёта), core/closed_wait.rs (монету забирает человек), core/return_again.rs, core/fills.rs (credited),
//! core/ledger_load.rs (loaded). От чего зависит: closed_next.rs, dex_account.rs, gateway (resolve_trade), gateway/closed_past.rs,
//! settings/closed_channels.rs. Настроек нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{Side, TradeResult};
use crate::gateway::closed_past;
use crate::settings::closed_channels;

use super::deal::{Deal, Step};
use super::engine::Core;

/// Причина продажи — для хронологии и итога.
pub const LATE: &str = "вошла после перестройки цепи";

/// Засчитывает вошедшую попытку. Возвращает: засчитана — сделку дальше ведёт sell::filled, вызывающий её больше не трогает. Ошибок нет:
/// адаптер не ответил — нет. Не async: сверка остатка сама стоит на пути продажи (как sell_next.rs).
pub fn counted<'a>(core: &'a Core, deal: &'a Deal) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
    Box::pin(async move {
        // Попытка на другой площадке — не о монетах здесь.
        let past: Vec<_> = closed_past::past(&deal.id).into_iter().filter(|p| p.req.venue == deal.at).collect();
        if past.is_empty() {
            return false;
        }
        let acc = super::dex_account::of_deal(core, &deal.id).ok().flatten();
        let Ok(gw) = core.inner.deps.gw.get_as(&deal.at, acc.as_ref()).await else {
            return false;
        };
        for p in past {
            let Ok(Some(mut r)) = gw.resolve_trade(p.req, &p.pend).await else {
                continue;
            };
            if r.filled_qty <= Decimal::ZERO {
                continue;
            }
            closed_past::settled(&deal.id, p.hash);
            r.request.asset = deal.held_asset().clone();
            let mut deal = deal.clone();
            deal.step = Step::Selling;
            deal.note(format!("Прежняя закрытая продажа {} {LATE}: {} по {}", r.venue_ref, r.filled_qty, super::quote_unit::px(&r)));
            // Отдельным продолжением: сверка остатка сама стоит в кадре продажи.
            super::sell_loop::hop(super::closed_next::filled(core, deal, r, LATE)).await;
            return true;
        }
        false
    })
}

/// Продажа `r` засчитана сделке. Другие сети — ничего. Ошибок нет.
pub fn credited(deal: &str, r: &TradeResult) {
    if r.request.side == Side::Sell
        && closed_channels::only(&r.request.venue.0)
        && let Some(hash) = r.chain.as_ref().map(|c| c.hash).or_else(|| r.venue_ref.parse().ok())
    {
        closed_past::settled(deal, hash);
    }
}

/// Сделка загружена после перезапуска: её засчитанные продажи — не прежние попытки, даже если строка кошелька их ещё помнит. Ошибок нет.
pub fn loaded(deal: &Deal) {
    if !matches!(deal.step, Step::Closed | Step::TakenOver) {
        deal.sells.iter().for_each(|r| credited(&deal.id, r));
    }
}
