//! Файл: core/queue_gas.rs
//! Что делает: решение 497 (E2, spec-Q §3.3; spec-T §3.4) — события газа кошелька DEX по застреванию очереди:
//! gas.buy_needed — в событии WalletQueue stall.gas_short появился (None → Some): на кошельке есть / нужно монеты газа,
//! nonce, операция, на какую попытку; gas.funded — исчез (Some → None): отмена после пополнения подписана, очередь
//! продолжает сама. Покупки газа через бота пока нет (spec-T Б — следующий подшаг): gas.funded — «пополнено вручную»;
//! адрес кошелька ядру не известен (маппинг хранит ключ, не адрес) — в тексте не пишется. Память прошлого gas_short —
//! по (площадка, кошелёк), на процесс.
//! Кто вызывает: core/queue_notify.rs (каждое событие WalletQueue).
//! От чего зависит: core/types (WalletQueue, GasShort), notify (через deps), core/gas_ticker.rs.
//! Настройки: notify.event.* (gas.buy_needed, gas.funded).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::send_stall::wei_to_gwei;
use crate::core::types::{AttemptKind, GasShort, WalletQueue, WalletQueueState};

use super::engine::Core;

/// Прошлый gas_short кошелька.
static PREV: LazyLock<Mutex<HashMap<(String, String), GasShort>>> = LazyLock::new(Default::default);

/// wei → монета газа (/10^18). Ошибок нет: не помещается — «?».
fn coin(wei: U256) -> String {
    wei_to_gwei(wei).map_or_else(|| "?".into(), |g| (g / Decimal::from(1_000_000_000u64)).normalize().to_string())
}

/// Что делает: смена gas_short (см. шапку). Принимает: ядро, событие, имя кошелька. Ошибок нет.
pub async fn on_event(core: &Core, q: &WalletQueue, name: &str) {
    let key = (q.venue.0.clone(), q.account.as_ref().map(|a| a.0.clone()).unwrap_or_default());
    let now = q.stall.as_ref().and_then(|s| s.gas_short.clone());
    let free = matches!(q.state, WalletQueueState::Free);
    let prev = {
        let mut m = PREV.lock().unwrap_or_else(|p| p.into_inner());
        match &now {
            Some(g) => m.insert(key, g.clone()),
            // Событие со stall без нехватки или свобода — нехватка снята; прочие события память не трогают.
            None if q.stall.is_some() || free => m.remove(&key),
            None => return,
        }
    };
    let ticker = super::gas_ticker::for_venue(core, &q.venue).unwrap_or_default();
    let (code, text) = match (&prev, &now, &q.stall) {
        (None, Some(g), Some(s)) => {
            let what = if g.for_attempt == AttemptKind::Replace { "замещение" } else { "отмену" };
            (
                "gas.buy_needed",
                format!(
                    "🔴 Нет газа на кошельке {name}\n🔴 На кошельке {} {ticker}, нужно {} {ticker} (на {what} nonce {}: {}).\n\
                     Пополните {ticker} кошелька — очередь подпишет отмену сама, как только монета придёт.",
                    coin(g.have_wei),
                    coin(g.need_wei),
                    g.nonce,
                    s.op
                ),
            )
        }
        (Some(_), None, _) if !free => (
            "gas.funded",
            format!("🟢 Газ пришёл\n🟢 кошелёк {name}: пополнено вручную; отмена подписана, очередь продолжает сама"),
        ),
        _ => return,
    };
    // ROUTES (notify/routes.rs): в «Неудачные»; в «Общий» — только если чат «Неудачные» не задан.
    let tag = crate::notify::routes::Tag::Plain;
    core.inner.deps.notify_tagged(code, Some(&q.venue.0), &text, tag).await;
}
