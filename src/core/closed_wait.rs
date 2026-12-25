//! Файл: core/closed_wait.rs
//! Что делает: решение 670 — продажа монеты в Ethereum, которую адаптер вернул не из-за очереди кошелька (gateway/closed_sale.rs):
//! - готового строителя блоков нет — продажа ждёт его сколько нужно: открытым каналом обмен не уходит никогда, монета остаётся в
//!   сделке. Событие send.sell_no_builder — сразу и каждые send.sell_wait_notice_s (не задана — 300). Строитель появился (настройки) —
//!   продажа идёт снова;
//! - билет подписанной котировки не вошёл — снова продажа сразу, по новой котировке.
//!
//! Повторы stuck.unsent_retries_max это не тратит: ничего не ушло и газа не стоило. Ожидание записано в сделке (builder_wait):
//! после перезапуска её продолжает restart_resolve.rs. Сделку забрал человек или она закрыта — ожидание кончается.
//! Кто вызывает: core/queue_wait.rs (sale), core/restart_resolve.rs (resume). От чего зависит: settings/closed_channels.rs, stuck.rs,
//! manual_sell.rs, ledger.rs, deps.rs. Настройки: send.sell_wait_notice_s [площадка]; готовность — channel.* строителей.

use std::time::{Duration, Instant};

use crate::gateway::closed_sale::Why;
use crate::settings::closed_channels::sells_ready;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;
use super::stuck_reason::StuckReason;

/// Как часто смотреть, не включили ли строителя: одно чтение признака в памяти.
const LOOK: Duration = Duration::from_secs(1);
/// send.sell_wait_notice_s не задана.
const NOTICE_S: u64 = 300;

/// Продолжение продажи (см. шапку). Принимает: ядро, сделку, ошибку адаптера, причину продажи, почему вернул. Ошибок нет.
pub async fn sale(core: &Core, mut deal: Deal, e: &OpError, why: &str, reason: Why) {
    if reason == Why::NoBuilder && !wait(core, &mut deal, &e.message).await {
        return;
    }
    if why == super::sell::BUTTON {
        return super::manual_sell::again(core, deal).await;
    }
    super::risk_count::auto(Box::pin(super::stuck::handle(core, deal, StuckReason::of_sell(e)))).await
}

/// После перезапуска: сделка ждала строителя или её бандл доказанно не вошёл — продажа идёт дальше своей задачей: ожидание не держит
/// выяснение прочих сделок. Принимает: сделку, перечитанную под замком, что выяснено. Возвращает: итог для сводки. Ошибки: сделка
/// изменилась — ничего не начато.
pub fn resume(core: &Core, deal: Option<Deal>, text: &str) -> Result<String, String> {
    let Some(mut deal) = deal else {
        return Err("сделка изменилась во время выяснения — продажа не продолжена".into());
    };
    let (core, text) = (core.clone(), text.to_string());
    deal.step = Step::Selling;
    deal.builder_wait = false;
    deal.note(format!("Выяснено после перезапуска: {text} — монета на кошельке, бот продаёт дальше"));
    let job = async move { super::stuck::handle(&core, deal, StuckReason::Unsent(text)).await };
    let trade = crate::gateway::urgency::Urgency::Trade;
    tokio::spawn(crate::gateway::urgency::scope(trade, super::risk_count::auto(job)));
    Ok("продажа не исполнялась — бот продаёт дальше".into())
}

/// Ждёт строителя. Возвращает: нет — сделки в этом виде больше нет (забрал человек, закрыта). Ошибок нет.
async fn wait(core: &Core, deal: &mut Deal, why: &str) -> bool {
    let s = &core.inner.deps.settings;
    let at = At { venue: Some(&deal.at.0), coin: None };
    let every = Duration::from_secs(s.integer("send.sell_wait_notice_s", at).unwrap_or(NOTICE_S).max(1));
    let (began, mut told) = (Instant::now(), None::<Instant>);
    deal.builder_wait = true;
    deal.note(format!("продажа ждёт строителя блоков Ethereum: {why}"));
    super::ledger::save(core, deal).await;
    while !sells_ready(s) {
        if told.is_none_or(|t| t.elapsed() >= every) {
            told = Some(Instant::now());
            let text = format!(
                "Сделка {}: продажа {} {} на {} ждёт строителя блоков уже {} с. {why}",
                deal.id,
                deal.qty,
                deal.held_asset().ticker,
                deal.at.0,
                began.elapsed().as_secs()
            );
            let deps = &core.inner.deps;
            deps.log(Level::Error, "send.sell_no_builder", Some(&deal.at.0), text.clone(), None).await;
            deps.notify("send.sell_no_builder", Some(&deal.at.0), &text).await;
        }
        tokio::time::sleep(LOOK).await;
        let same = lk(&core.inner.deals).get(&deal.id).is_some_and(|d| d.step == deal.step && d.builder_wait);
        if !same {
            return false;
        }
    }
    deal.builder_wait = false;
    deal.note(format!("строитель блоков готов — продажа идёт снова, ждали {} с", began.elapsed().as_secs()));
    super::ledger::save(core, deal).await;
    true
}

#[cfg(test)]
#[path = "closed_wait_tests.rs"]
mod tests;
