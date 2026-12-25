//! Файл: core/closed_wait.rs
//! Что делает: решение 670 — продажа монеты в Ethereum, которую адаптер вернул не из-за очереди кошелька (gateway/closed_sale.rs):
//! - готового строителя блоков нет — продажа ждёт его сколько нужно: открытым каналом обмен не уходит никогда, монета остаётся в
//!   сделке. Событие send.sell_no_builder — сразу и каждые send.sell_wait_notice_s (не задана — 300). Строитель появился (настройки) —
//!   продажа идёт снова;
//! - продажа не вошла send.sell_misses_max блоков подряд (или билет подписанной котировки не вошёл) — ход продажи монеты уже отдан
//!   другим сделкам, а эта продаёт снова: новая котировка, те же правила. «Монета застряла» об этом не шлётся; через
//!   send.sell_miss_notice_blocks блоков (не задана — 5) и дальше с тем же шагом — событие send.sell_missed;
//! - монету просит человек (core/closed_take.rs) — в полёте ничего нет, монета его.
//!
//! Повторы stuck.unsent_retries_max это не тратит: ничего не ушло и газа не стоило. Ожидание записано в сделке (builder_wait):
//! после перезапуска её продолжает restart_resolve.rs. Сделку забрал человек или она закрыта — ожидание кончается.
//! Кто вызывает: core/queue_wait.rs (sale), core/restart_resolve.rs (resume). От чего зависит: settings/closed_channels.rs, stuck.rs,
//! manual_sell.rs, sell.rs, closed_late.rs, manual_own/hold.rs, ledger.rs, deps.rs. Настройки: send.sell_wait_notice_s,
//! send.sell_miss_notice_blocks [площадка]; готовность — channel.* строителей.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::gateway::closed_sale::{self, Why};
use crate::notify::acts::e::take_sale;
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
/// send.sell_miss_notice_blocks не задана.
const NOTICE: u64 = 5;

/// Причина первой продажи сделки в sell.rs: «продать, если выгодно».
const PROFIT: &str = "выгодно";

tokio::task_local! {
    /// Одно уведомление «Монета застряла» не слать: сделка не застряла, а повторяет ту же продажу.
    static QUIET: Cell<bool>;
}

/// Промолчать ли об этом входе в режим застрявшей монеты (core/deps.rs notify). Отметка одноразовая. Ошибок нет.
pub fn hushed() -> bool {
    QUIET.try_with(|q| q.replace(false)).unwrap_or(false)
}

/// Продолжение продажи (см. шапку). Принимает: ядро, сделку, ошибку адаптера, причину продажи, почему вернул. Ошибок нет.
pub async fn sale(core: &Core, mut deal: Deal, e: &OpError, why: &str, reason: Why) {
    let id = deal.id.clone();
    if reason == Why::Missed {
        told(core, &deal).await;
    } else if !wait(core, &mut deal, &e.message).await {
        closed_sale::idle(&id);
        return;
    }
    if let Some(who) = closed_sale::idle(&id) {
        return taken(core, deal, why, &who).await;
    }
    if why == super::sell::BUTTON {
        return super::manual_sell::again(core, deal).await;
    }
    // Правило прежнее: первая продажа — «выгодно»; продажа из режима застрявшей монеты — снова по его порогам.
    if why == PROFIT {
        return super::risk_count::auto(Box::pin(super::sell::sell_or_stuck(core, deal))).await;
    }
    let again = Box::pin(super::stuck::handle(core, deal, StuckReason::of_sell(e)));
    QUIET.scope(Cell::new(true), super::risk_count::auto(again)).await
}

/// Невходов набралось на событие — сказать человеку, с кнопкой «Беру на себя». Ошибок нет.
async fn told(core: &Core, deal: &Deal) {
    let deps = &core.inner.deps;
    let at = At { venue: Some(&deal.at.0), coin: None };
    let every = deps.settings.integer("send.sell_miss_notice_blocks", at).unwrap_or(NOTICE);
    let Some(n) = closed_sale::due(&deal.id, every) else {
        return;
    };
    let text = format!(
        "Сделка {}: продажа {} {} на {} не входит в блок — попыток {}, {} с, {} блоков. Газ не потрачен, монета на кошельке. Бот продаёт \
         дальше каждый блок, пока цена не хуже допустимой",
        deal.id,
        deal.qty,
        deal.held_asset().ticker,
        deal.at.0,
        n.tries,
        n.secs,
        n.blocks
    );
    deps.notify_acts("send.sell_missed", Some(&deal.at.0), &text, vec![take_sale(&deal.id)]).await;
}

/// Монета — человеку: в полёте ничего нет. Прежняя попытка всё же вошла — продано, отдавать нечего. Ошибок нет.
async fn taken(core: &Core, deal: Deal, why: &str, who: &str) {
    if super::closed_late::counted(core, &deal).await {
        return;
    }
    super::manual_outcome::failed(core, &deal, why, "монету забрал человек").await;
    let reason = format!("закрытая продажа на {} не вошла в блок — забрал человек", deal.at.0);
    super::manual_own::hold::take(core, deal, reason, who).await;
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

/// Ждёт строителя или просьбы забрать монету. Возвращает: нет — сделки в этом виде больше нет (забрал человек, закрыта). Ошибок нет.
async fn wait(core: &Core, deal: &mut Deal, why: &str) -> bool {
    let s = &core.inner.deps.settings;
    let at = At { venue: Some(&deal.at.0), coin: None };
    let every = Duration::from_secs(s.integer("send.sell_wait_notice_s", at).unwrap_or(NOTICE_S).max(1));
    let (began, mut told) = (Instant::now(), None::<Instant>);
    deal.builder_wait = true;
    deal.note(format!("продажа ждёт строителя блоков Ethereum: {why}"));
    super::ledger::save(core, deal).await;
    while !sells_ready(s) && !closed_sale::asked(&deal.id) {
        if told.is_none_or(|t| t.elapsed() >= every) {
            told = Some(Instant::now());
            closed_sale::touch(&deal.id);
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
            deps.notify_acts("send.sell_no_builder", Some(&deal.at.0), &text, vec![take_sale(&deal.id)]).await;
        }
        tokio::time::sleep(LOOK).await;
        let same = lk(&core.inner.deals).get(&deal.id).is_some_and(|d| d.step == deal.step && d.builder_wait);
        if !same {
            return false;
        }
    }
    deal.builder_wait = false;
    deal.note(format!("ожидание строителя блоков кончилось через {} с", began.elapsed().as_secs()));
    super::ledger::save(core, deal).await;
    true
}

#[cfg(test)]
#[path = "closed_wait_tests.rs"]
mod tests;
