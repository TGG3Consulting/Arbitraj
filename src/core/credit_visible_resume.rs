//! Файл: core/credit_visible_resume.rs
//! Что делает: решения 522, 660 — возврат сделки в работу автоматикой (попытка credit_recover_try.rs сторожа после
//! предела или круга сверки) — путь кнопки «Продать сейчас» (manual_halted.rs sell_halted), но без ручного признака
//! (risk_count::manual не ставится) и без коридора 521. Алерт уже снят попыткой под замком.
//! - Одна сделка на монету (решение 118, coin_ride::take): занято — алерт возвращается как был, попытка позже.
//! - У сделки остаток «не присвоено» — решается как у кнопок (credit_rest::for_button): решено — продолжаем; сделка
//!   закрыта или отдана человеку — конец; не решить сейчас — алерт возвращается, попытка позже.
//! - Остатка нет — сделку готовит попытка: снова «ждёт доли» с количеством = запись депозита (фактическую долю тут же
//!   решает credit_visible::settle: sell_fact::before → remain_fact::reconcile_as) или запись памяти с решённой долей.
//!
//! Дальше — шаг «продажа», строка хронологии, журнал core.credit_fact (Info), уведомление deal.credit_visible, запись
//! учёта и sell::sell_or_stuck в своей задаче (порог убытка перегона — заново, на этом количестве); монета освобождается
//! после неё (coin_ride::free_active).
//!
//! Кто вызывает: core/credit_recover_try.rs (attempt).
//! От чего зависит: coin_ride.rs, credit_rest.rs, credit_fact.rs, credit_lock.rs, manual.rs, ledger.rs, sell.rs,
//! gateway/exit_scope.rs, deps.rs.
//! Настройки: нет.

use crate::core::types::StuckAlert;
use crate::storage::journal::Level;

use super::coin_key::CoinKey;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что делает: возвращает алерт на место (вернуть как был). Принимает: ядро, алерт, копию сделки. Ошибок нет.
async fn put_back(core: &Core, alert: StuckAlert, deal: Deal) {
    lk(&core.inner.alerts).insert(alert.id.clone(), (alert, deal));
    super::manual::persist(core).await;
}

/// Что делает: возврат (шапка). Принимает: ядро, снятый алерт с копией сделки, сделку для работы, почему возвращаем.
/// Возвращает: true — алерт отработан; false — алерт возвращён, попытка позже. Ошибок нет.
pub async fn resume(core: &Core, taken: (StuckAlert, Deal), mut deal: Deal, why: &str) -> bool {
    let (alert, copy) = taken;
    let key = CoinKey::of(deal.held_asset());
    if !super::coin_ride::take(core, &key) {
        put_back(core, alert, copy).await;
        return false;
    }
    if super::credit_fact::rest(&deal).is_some() {
        match Box::pin(super::credit_rest::for_button(core, &mut deal)).await {
            Ok(None) => {}
            Ok(Some(_)) => {
                super::manual::persist(core).await;
                super::coin_ride::free_active(core, &key);
                return true;
            }
            Err(_) => {
                put_back(core, alert, deal).await;
                super::coin_ride::free_active(core, &key);
                return false;
            }
        }
    }
    deal.step = Step::Selling;
    deal.fact_fresh = None;
    let text = format!(
        "{}: депозит стал виден после алерта — {why} (решения 522, 660); сделка возвращена в работу: факт, доля, \
         продажа",
        deal.id
    );
    deal.note(text.clone());
    super::credit_lock::sync(core, &deal);
    super::manual::persist(core).await;
    super::manual::publish(core);
    Box::pin(super::ledger::save(core, &deal)).await;
    Box::pin(core.inner.deps.log(
        Level::Info,
        "core.credit_fact",
        Some(&deal.at.0),
        text,
        None,
    ))
    .await;
    // Решение 522 (Тигран 13.12): сообщение в Telegram — событие уведомлений deal.credit_visible (notify/catalog.rs).
    let tg = format!(
        "Сделка {} возвращена в работу: депозит появился — {} на {}, {why}",
        deal.id, deal.direction.asset.ticker, deal.at.0
    );
    Box::pin(
        core.inner
            .deps
            .notify("deal.credit_visible", Some(&deal.at.0), &tg),
    )
    .await;
    let c = core.clone();
    tokio::spawn(crate::gateway::exit_scope::carry(async move {
        super::sell_loop::hop(super::sell_entry::first(&c, deal)).await;
        super::coin_ride::free_active(&c, &key);
    }));
    true
}
