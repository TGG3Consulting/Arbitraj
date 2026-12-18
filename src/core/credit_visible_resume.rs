//! Файл: core/credit_visible_resume.rs
//! Что делает: решение 522, возврат сделки в работу сторожем после предела (credit_visible_watch.rs) — путь кнопки
//! «Продать сейчас» (manual_halted.rs sell_halted), но автоматикой: без ручного признака (risk_count::manual не
//! ставится) и без коридора 521. Алерт уже снят сторожем под lk(alerts).
//! - Одна сделка на монету (решение 118, coin_ride::take): занято — алерт возвращается как был, сторож слушает дальше.
//! - У сделки остаток «не присвоено» — решается как у кнопок (credit_rest::for_button): решено — продолжаем; сделка
//!   закрыта или отдана человеку — конец; не решить сейчас — алерт возвращается, сторож слушает дальше.
//! - Остатка нет — запись зачисления снова «ждёт доли» (снимок при взводе), количество = запись депозита (как после
//!   зачисления); фактическую долю тут же решает credit_apply::own по свежему факту (sell_fact::before →
//!   remain_fact::reconcile_as).
//!
//! Дальше — шаг «продажа», строка хронологии, журнал core.credit_fact (Info), уведомление deal.credit_visible, запись учёта и sell::sell_or_stuck в
//! своей задаче; монета освобождается после неё (coin_ride::free_active).
//!
//! Кто вызывает: core/credit_visible_watch.rs (run).
//! От чего зависит: coin_ride.rs, credit_rest.rs, credit_fact.rs, credit_lock.rs, manual.rs, ledger.rs, sell.rs,
//! gateway/exit_scope.rs, deps.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::StuckAlert;
use crate::storage::journal::Level;

use super::coin_key::CoinKey;
use super::credit_visible_watch::Armed;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что делает: возвращает алерт на место (вернуть как был). Принимает: ядро, алерт, копию сделки. Ошибок нет.
async fn put_back(core: &Core, alert: StuckAlert, deal: Deal) {
    lk(&core.inner.alerts).insert(alert.id.clone(), (alert, deal));
    super::manual::persist(core).await;
}

/// Что делает: возврат (шапка). Принимает: ядро, снятый алерт с копией сделки, взвод, прибавку пула.
/// Возвращает: true — сторож больше не нужен; false — алерт возвращён, слушать дальше. Ошибок нет.
pub async fn resume(core: &Core, taken: (StuckAlert, Deal), a: &Armed, gain: Decimal) -> bool {
    let (alert, mut deal) = taken;
    let key = CoinKey::of(deal.held_asset());
    if !super::coin_ride::take(core, &key) {
        put_back(core, alert, deal).await;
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
    } else {
        deal.credit = a.snap.credit.clone();
        deal.qty = a.record;
    }
    deal.step = Step::Selling;
    deal.fact_fresh = None;
    let text = format!(
        "{}: депозит стал виден после алерта — прибавка {gain} при записи {} (решение 522); сделка возвращена в работу: \
         факт, доля, продажа",
        deal.id, a.record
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
        "Сделка {} возвращена в работу: депозит появился — {} на {}, прибавка {gain} (запись {})",
        deal.id, deal.direction.asset.ticker, deal.at.0, a.record
    );
    Box::pin(
        core.inner
            .deps
            .notify("deal.credit_visible", Some(&deal.at.0), &tg),
    )
    .await;
    let c = core.clone();
    tokio::spawn(crate::gateway::exit_scope::carry(async move {
        super::sell::sell_or_stuck(&c, deal).await;
        super::coin_ride::free_active(&c, &key);
    }));
    true
}
