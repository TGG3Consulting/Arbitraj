//! Файл: core/manual_own/hold.rs
//! Что делает: «Беру на себя» (решение 37) — конец, общий для кнопки алерта (manual.rs take_over) и ждущей частичной сделки
//! (partial_cmd.rs, решение 588): сделка — «Беру на себя», монеты списаны из учёта бота, запись «Монеты у вас» на экране и в
//! Telegram, уведомление manual.taken. Вынесено из manual.rs дословно.
//! Кто вызывает: manual.rs (take_over), partial_cmd.rs (take).
//! От чего зависит: ledger.rs (finish), proceeds_wait.rs (wake), manual.rs (persist), ids.rs, notify/human.rs, engine.rs.
//! Настройки: нет.

use chrono::Utc;

use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::types::ManualHolding;
use crate::notify::human::{self as hu, Msg};

/// Монеты сделки — человеку. Принимает: ядро, сделку (её запись уже снята вызывающим), причину, кто нажал.
/// Возвращает: текст ответа. Ошибок нет.
pub async fn take(core: &Core, mut deal: Deal, reason: String, who: &str) -> String {
    let h = ManualHolding {
        id: crate::core::ids::uuid_v4().unwrap_or_else(|_| deal.id.clone()),
        deal_id: deal.id.clone(),
        venue: deal.at.clone(),
        asset: deal.held_asset().clone(),
        qty: deal.qty,
        reason: format!("{reason} (взял: {who})"),
        taken_at: Utc::now(),
    };
    crate::core::ledger::finish(
        core,
        &mut deal,
        Step::TakenOver,
        "«Беру на себя» — монеты у человека",
    )
    .await;
    // Решение 770: K мог прийти, пока записи ещё не было, — без неё оценка сделки в итог дня не идёт (proceeds_wait.rs revalue).
    let waits = crate::core::proceeds_ledger::waits_k(&deal);
    lk(&core.inner.holdings).insert(h.id.clone(), (h.clone(), deal));
    if waits {
        crate::core::proceeds_wait::wake(core);
    }
    crate::core::manual::persist(core).await;
    let text = format!(
        "{} {} на {} — у вас ({})",
        hu::qty(h.qty),
        h.asset.ticker,
        hu::venue(&h.venue.0),
        h.reason
    );
    let tg = Msg::new(hu::INFO, "Монеты взяты на себя — бот их больше не ведёт")
        .kv(
            "Монеты",
            format!(
                "{} {} на {}",
                hu::qty(h.qty),
                h.asset.ticker,
                hu::venue(&h.venue.0)
            ),
        )
        .reason(&h.reason)
        .todo("продать самому и нажать «Продано вручную» или «Вернуть боту»")
        .id(&h.deal_id)
        .render();
    core.inner
        .deps
        .notify("manual.taken", Some(&h.venue.0), &tg)
        .await;
    text
}
