//! Файл: core/queue_notify.rs
//! Что делает: очередь транзакций кошелька DEX в ядре — состояние в живой поток интерфейса (CoreEvent::WalletQueue →
//! /api/ws) и уведомления только на смену состояния: «остановлена до ручной проверки» (send.queue_halted) и снятие
//! остановленной (send.queue_released). Обычное «свободна» после транзакции и «ждёт итога» — без уведомлений.
//! Решение 496: событие «свободна» снимает у паузы кошелька «исход неизвестен» основание «ждём очередь»
//! (wallet_outcome.rs queue_free) — журнал core.control.
//! Решение 497 (spec-T А.1, А.6): каждое событие со stall / resolved — в алерт застревания (notify/queue_alert.rs);
//! тревога остановки и снятия — с кружками 🔴/🟢 и своим заголовком в тексте.
//! Кто вызывает: core/tick.rs (событие адаптера WalletQueue).
//! От чего зависит: engine.rs, view.rs, deps.rs (notify).
//! Настройки: notify.event.* (send.queue_halted, send.queue_released).

use super::engine::Core;
use super::view::CoreEvent;

/// Очередь кошелька DEX: в живой поток интерфейса — всегда; уведомление — только на смену состояния:
/// стала «остановлена до ручной проверки» (send.queue_halted) или остановленную сняли (send.queue_released).
/// Обычное «свободна» после транзакции и «ждёт итога» — без уведомления. Ошибок нет.
pub async fn wallet_queue(
    core: &Core,
    q: crate::core::types::WalletQueue,
    prev: Option<crate::core::types::WalletQueueState>,
) {
    use crate::core::types::WalletQueueState as S;
    core.inner.live.send(CoreEvent::WalletQueue(q.clone()));
    // Решение 496: очередь свободна — у паузы кошелька «исход неизвестен» снимается основание «ждём очередь»
    // (операция без опроса: судьбу nonce установил адаптер или очередь снял человек).
    if let (S::Free, Some(a)) = (&q.state, &q.account) {
        let key = super::wallet_pause::key(core, &q.venue, &a.0);
        let lifted =
            super::wallet_outcome::queue_free(&mut super::engine::lk(&core.inner.risk), &key);
        if let Some(p) = lifted {
            super::risk::publish(core);
            let text = format!(
                "Пауза {} снята: очередь свободна (была: {})",
                p.who(),
                p.why
            );
            let deps = &core.inner.deps;
            deps.log(
                crate::storage::journal::Level::Info,
                "core.control",
                Some(&q.venue.0),
                &text,
                None,
            )
            .await;
        }
    }
    let was_halted = matches!(prev, Some(S::Halted { .. }));
    let venue = q.venue.0.clone();
    // Решение 132: у каждого кошелька своя очередь — в тексте имя кошелька.
    let who = match &q.account {
        Some(a) => {
            let name = core
                .inner
                .deps
                .settings
                .accounts()
                .wallet(&a.0)
                .map(|w| w.name);
            format!("{venue} «{}»", name.unwrap_or_else(|| a.0.clone()))
        }
        None => venue.clone(),
    };
    // Решение 497 (spec-T А.1): алерт застревания — по stall / resolved события (notify/queue_alert.rs).
    if q.stall.is_some() || q.resolved.is_some() || matches!(q.state, S::Free) {
        let name = q.account.as_ref().map(|a| {
            core.inner
                .deps
                .settings
                .accounts()
                .wallet(&a.0)
                .map(|w| w.name)
                .unwrap_or_else(|| a.0.clone())
        });
        let ticker = super::gas_ticker::for_venue(core, &q.venue).unwrap_or_default();
        let name = name.unwrap_or_else(|| venue.clone());
        crate::notify::queue_alert::on_event(&core.inner.deps.notifier, &q, &name, &ticker);
        // Решение 497 (E2): смена нехватки газа — gas.buy_needed / gas.funded (core/queue_gas.rs).
        super::queue_gas::on_event(core, &q, &name).await;
        // Решение 497 (M1): повторный вопрос «Продать?» (stall.ask) — manual.gas_reask (manual_gas.rs).
        super::manual_gas::on_queue(core, &q, &name).await;
    }
    let (code, text) = match &q.state {
        S::Halted { reason, .. } if !was_halted => (
            "send.queue_halted",
            format!(
                "🔴 Кошелёк DEX остановлен до проверки\n🔴 {who}: отправки остановлены до ручной проверки — {reason}"
            ),
        ),
        // Решение 408 (9б): снята адаптером по квитанции — его пометка («снята автоматически: транзакция … вошла в блок»).
        S::Free if was_halted => (
            "send.queue_released",
            match &q.note {
                Some(n) => format!("🟢 Кошелёк DEX снова работает\n🟢 {who}: {n}"),
                None => format!(
                    "🟢 Кошелёк DEX снова работает\n🟢 {who}: очередь кошелька снята после ручной проверки"
                ),
            },
        ),
        _ => return,
    };
    // Решение 408: «Снять очередь кошелька» на тревоге остановки (e:qh — notify/press_event.rs: состояние очереди и
    // nonce — по нажатию, второе подтверждение при незанятом nonce; команда ядра ReleaseWalletQueue).
    let acts = if code == "send.queue_halted" {
        let w = q.account.as_ref().map(|a| a.0.as_str());
        vec![crate::notify::acts::e::release_queue(&venue, w, "кошелька")]
    } else {
        Vec::new()
    };
    core.inner
        .deps
        .notify_acts(code, Some(&venue), &text, acts)
        .await;
}
