//! Файл: core/cash_return_state/commit.rs
//! Что делает: правка возврата в учёте сделки под замком и всё, что за ней следует (вынесено из cash_return_pieces.rs):
//! затраты возврата — в итог, сохранение, отложенные уведомления (deal.closed, «Итог группы»).
//! Решение 624: commit_past — правка пришла позже, чем ушли деньги: затраты — в день вывода (deal_return_cost/past.rs), а
//! отложенные deal.closed отдаются вызывающему — о многих сделках он сообщит разом; причина остаётся в сделке до отправки.
//! Решение 770: commit_sure — последствия только после «записано» (итог обмена, cash_swap/settle.rs).
//! Кто вызывает: cash_return_pieces.rs, cash_return_came.rs, cash_return_way.rs, cash_swap, cash_return_state/restart.rs.
//! От чего зависит: deal_return_cost.rs, drawdown_pending.rs, deal_closed.rs, group_notice.rs, ledger.rs. Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::manual_own::human_sale;
use crate::core::types::VenueId;
use crate::core::{cash_return_attempt, cash_swap, deal_closed, deal_return_cost, drawdown_pending, group_notice, ledger};

/// Что изменила правка.
struct Edit<T> {
    deal: Deal,
    /// На сколько выросли затраты возврата и сколько плановых затрат возврата снято с просадки.
    cost: Decimal,
    freed: Decimal,
    closed: Option<String>,
    total: Option<String>,
    /// Почему база не приняла запись; None — приняла.
    refused: Option<String>,
    out: T,
}

/// Правка под замком и сохранение; notice — как взять отложенное deal.closed. None — сделки нет в учёте. Ошибок нет.
async fn edit<T>(
    core: &Core,
    deal: &str,
    notice: fn(&mut Deal) -> Option<String>,
    f: impl FnOnce(&mut Deal) -> T,
) -> Option<Edit<T>> {
    let mut e = {
        let mut deals = lk(&core.inner.deals);
        let x = deals.get_mut(deal)?;
        let planned = drawdown_pending::pending_cost(x);
        let out = f(x);
        let cost = deal_return_cost::apply(x);
        let freed = planned - drawdown_pending::pending_cost(x);
        let closed = notice(x);
        let total = group_notice::take(x);
        Edit { deal: x.clone(), cost, freed, closed, total, refused: None, out }
    };
    e.refused = ledger::save_now(core, deal).await;
    Some(e)
}

/// Правка, затраты, сохранение, уведомления — как cash_return_state::set. Принимает: ядро, ID сделки, правку. Возвращает: что
/// вернула правка; None — сделки нет в учёте. Ошибок нет.
pub(in crate::core) async fn commit<T>(core: &Core, deal: &str, f: impl FnOnce(&mut Deal) -> T) -> Option<T> {
    let e = edit(core, deal, deal_closed::take_ready, f).await?;
    Some(told(core, e).await)
}

/// Решение 770: то же, но дальше — только после «записано»: итог обмена, которого нет в базе, перезапуск нашёл бы и засчитал второй раз, а затраты легли бы в итог дня дважды.
/// База не приняла — причина в хронологию один раз, запись повторяется через паузу опроса биржи `at`. Принимает: ещё — биржу. Возвращает: как commit. Ошибок нет.
pub(in crate::core) async fn commit_sure<T>(core: &Core, deal: &str, at: &VenueId, f: impl FnOnce(&mut Deal) -> T) -> Option<T> {
    let mut e = edit(core, deal, deal_closed::take_ready, f).await?;
    if let Some(why) = e.refused.take() {
        let text = format!("Возврат стоит: {}; бот повторит сам", human_sale::no_record(&why));
        cash_return_attempt::note(core, deal, &text).await;
        while ledger::save_now(core, deal).await.is_some() {
            cash_swap::pause(core, at).await;
        }
    }
    Some(told(core, e).await)
}

/// Последствия записанной правки: итог дня, отложенные уведомления. Ошибок нет.
async fn told<T>(core: &Core, e: Edit<T>) -> T {
    deal_return_cost::after(core, &e.deal, e.cost).await;
    if let Some(why) = e.closed {
        deal_closed::send(core, &e.deal, &why).await;
    }
    if let Some(t) = e.total {
        group_notice::send(core, &e.deal, &t).await;
    }
    e.out
}

/// То же для вывода, ушедшего в `at` (см. шапку). Принимает: ещё — куда сложить отложенные deal.closed. Ошибок нет.
pub(super) async fn commit_past<T>(
    core: &Core,
    deal: &str,
    at: DateTime<Utc>,
    closed: &mut Vec<(Deal, String)>,
    f: impl FnOnce(&mut Deal) -> T,
) -> Option<T> {
    let e = edit(core, deal, |d| deal_closed::ready(d), f).await?;
    deal_return_cost::past::after(core, &e.deal, (e.cost, e.freed), at).await;
    if let Some(t) = e.total {
        group_notice::send(core, &e.deal, &t).await;
    }
    closed.extend(e.closed.map(|why| (e.deal, why)));
    Some(e.out)
}
