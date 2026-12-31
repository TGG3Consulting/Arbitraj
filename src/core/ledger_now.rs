//! Файл: core/ledger_now.rs
//! Что делает: сохранение сделки, которую в это же время правят другие задачи (перегон, зачисление, человек): правка уже
//! сделана в учёте под его замком, сохраняется ТЕКУЩАЯ запись учёта. ledger::save вставляет в учёт переданную копию — снятая до
//! чужой правки, она стёрла бы отметку «вывод принят» или «вернулись», и «Перегнать» отправил бы деньги второй раз (решение
//! 587, критика; прежде — решение 405, ревью 6, М1).
//! - save_now — как ledger::save, но без вставки: те же наборы, база, интерфейс и последствия;
//! - write — только база: пока шла запись, сделку поправили ещё раз — пишется снова, в базе остаётся последняя;
//! - tracked, told — общие части ledger::save и save_now.
//!
//! Кто вызывает: ledger.rs (save), cash_return_{state,pieces,attempt}.rs, cash_accepted.rs, manual_own/human_sale.rs (confirm),
//! manual_cash.rs, coin_group_flush.rs, deal_book.rs, deal_gas.rs, transfer_locked.rs, withdraw_wait.rs, credit_cross_report.rs,
//! credit_rest_lock.rs, credit_rest_park.rs, closed_wait.rs. Где сохранять копию можно — таблица tests/core_save_copy_guard.rs.
//! От чего зависит: persist.rs, unsettled.rs, sale_marks.rs, fund_book_core.rs, window_deal.rs, feed_hold.rs, net_hold.rs,
//! ride_trail.rs, coin_group.rs, cash_swap/wake.rs, view.rs, engine.rs.
//! Настройки: нет.

use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::view::CoreEvent;
use crate::storage::journal::Level;

/// Наборы и деньги по записи учёта — сразу после её правки, до базы. Принимает: ядро, запись. Ошибок нет.
pub(super) fn tracked(core: &Core, rec: &Deal) {
    // Решение 405 (М2): набор сделок, которые ещё что-то держат (unsettled.rs) — после записи учёта.
    crate::core::unsettled::track(core, rec);
    // Решение 464 (t238, ревью): набор «исход продажи неизвестен» по (площадка, монета) — sale_marks.rs.
    crate::core::sale_marks::track(core, rec);
    // Решение 577 (В16): сделка или часть закрыта — её записи книги денег сделки снимаются (fund_book_core.rs).
    crate::core::fund_book_core::on_saved(rec);
    // Решение 405 (ревью Н3): сделка сохранена (могла уйти с пути) — ожидания ручных действий проверяют монету.
    core.inner.coin_wake.notify_waiters();
    super::recompute_exposure(core);
    // Решение 770: сделка стала держать меньше — деньги свободны обмену и покупке. Списков валют нет — одно сравнение.
    crate::core::cash_swap::wake::tracked(core, rec);
}

/// Интерфейс и последствия сохранения — после базы. Принимает: ядро, запись. Ошибок нет.
pub(super) fn told(core: &Core, rec: &Deal) {
    if let Ok(v) = serde_json::to_value(crate::core::cash_return_state::shown(rec)) {
        core.inner.live.send(CoreEvent::Deal(v));
    }
    core.inner.duty.saved(core, rec);
    crate::core::feed_hold::on_saved(core, rec); // Решение 196: сделка закрылась — снять поток выключенной площадки.
    // Решение 489: сеть выключенной площадки DEX захвачена этой сделкой или отпущена — один толчок (net_hold.rs).
    crate::core::net_hold::on_saved(core, rec);
    // Решение 394: сделка группы докупки — след её продажи (ride_trail.rs) и общий возврат, если она ушла с пути
    // последней из идущих (coin_group.rs); без группы — ничего.
    if rec.group.is_some() {
        crate::core::ride_trail::note(core, rec);
        crate::core::coin_group::on_saved(core, rec);
    }
}

/// Текущая запись учёта. Ошибок нет.
fn current(core: &Core, id: &str) -> Option<Deal> {
    lk(&core.inner.deals).get(id).cloned()
}

/// Текущая запись — в базу, с подтверждением; изменилась за время записи — ещё раз. Принимает: ядро, id сделки.
/// Возвращает: записанное (None — сделки нет). Ошибки: база не приняла запись.
pub(in crate::core) async fn write(core: &Core, id: &str) -> Result<Option<Deal>, String> {
    let mut wrote = None;
    loop {
        let Some(rec) = current(core, id) else {
            return Ok(None);
        };
        let body = serde_json::to_value(&rec).map_err(|e| e.to_string())?;
        if wrote.as_ref() == Some(&body) {
            return Ok(Some(rec));
        }
        let saved = crate::core::persist::save_deal(&core.inner.deps.db, &rec).await;
        saved.map_err(|e| e.to_string())?;
        wrote = Some(body);
    }
}

/// Сохранить сделку, правка которой уже в учёте. Принимает: ядро, id сделки. Возвращает: почему база не приняла запись (уже в
/// журнале); None — записана или сделки нет. Кому это важно — перевод денег: без записи его не начинают.
pub(in crate::core) async fn save_now(core: &Core, id: &str) -> Option<String> {
    let mut rec = current(core, id)?;
    // Решение 394 (ревью 3, п. 13): группа докупки, шаг вне пути — пометка, как в ledger::save, но в самой записи учёта.
    if let Some(m) = crate::core::coin_group_left::mark(core, &rec)
        && let Some(d) = lk(&core.inner.deals).get_mut(id)
    {
        crate::core::coin_group_left::keep(d, &m);
        rec = d.clone();
    }
    // Решения 125, 245: единица монеты, задача окон и цена DEX на объём — как в ledger::save.
    crate::core::settlement_unit::observe(core, &rec);
    core.inner.window_kick.notify_one();
    crate::core::window_deal::saved(core, &rec);
    tracked(core, &rec);
    let failed = write(core, id).await.err();
    if let Some(e) = &failed {
        let text = format!("Сделка {id} не сохранена: {e}");
        core.inner.deps.log(Level::Error, "core.ledger", None, text, None).await;
    }
    if let Some(rec) = current(core, id) {
        told(core, &rec);
    }
    failed
}
