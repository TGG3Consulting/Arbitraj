//! Файл: core/closed_late.rs
//! Что делает: решение 670 — закрытая продажа, признанная невошедшей, вошла после перестройки цепи, а сделка ещё открыта: монет на кошельке
//! меньше учёта. Без этого сверка остатка закрыла бы сделку как пустую, без выручки. Прежние попытки (gateway/closed_sale.rs past) по
//! очереди спрашиваются у адаптера; вошедшая засчитывается той же функцией, что живая продажа (sell::filled).
//! Попыток не было (другие сети, обычные продажи) — ни одного запроса.
//! Кто вызывает: core/remain_fact.rs (монет меньше учёта), core/closed_wait.rs (монету забирает человек). От чего зависит: sell.rs,
//! dex_account.rs, gateway (resolve_trade), gateway/closed_sale.rs. Настроек нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::gateway::closed_sale;

use super::deal::{Deal, Step};
use super::engine::Core;

/// Причина продажи — для хронологии и итога.
pub const LATE: &str = "вошла после перестройки цепи";

/// Засчитывает вошедшую попытку. Возвращает: засчитана — сделку дальше ведёт sell::filled, вызывающий её больше не трогает. Ошибок нет:
/// адаптер не ответил — нет. Не async: сверка остатка сама стоит на пути продажи (как sell_next.rs).
pub fn counted<'a>(core: &'a Core, deal: &'a Deal) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
    Box::pin(async move {
        let past = closed_sale::past(&deal.id);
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
            closed_sale::done(&deal.id);
            r.request.asset = deal.held_asset().clone();
            let mut deal = deal.clone();
            deal.step = Step::Selling;
            deal.note(format!("Прежняя закрытая продажа {} {LATE}: {} по {}", r.venue_ref, r.filled_qty, r.avg_price));
            super::sell::filled(core, deal, r, LATE).await;
            return true;
        }
        false
    })
}
