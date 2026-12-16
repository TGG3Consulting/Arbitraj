//! Файл: core/quote_switch.rs
//! Что делает: решение 542 — смена котируемой монеты биржи (venue.quote_asset, например USDT → USDC) поднимает
//! подписку этой биржи заново. Подписка меняется, только когда меняется список монет (sub_state.rs begin), а список
//! монет биржи от валюты не зависит — без сброса биржа оставалась на стаканах и справочнике пар прежней валюты до
//! перечитывания по сроку venue.symbols_refresh_s (живой случай 16.12.2026: Gate USDT → USDC в 11:27:24, до 11:38:17 —
//! 659 предупреждений «INVALID_CURRENCY_PAIR X_USDC»). Сброс (sub_state.rs invalidate) — и пересборка, которую
//! изменение этой настройки и так толкает (rebuild.rs REGISTRY), подписывает биржу заново; адаптер в подписке видит
//! справочник чужой валюты и перечитывает его сразу (gateway/symbols_quote.rs, ensure_fresh всех бирж), так что стаканы,
//! символы и SpotPairs ядру — по парам новой валюты. Запись в журнал core.subscribe.
//! Сохранение того же значения изменением настройки не считается (settings/store.rs) — сброса нет.
//! Кто вызывает: core/rebuild.rs (watch_settings — до толчка пересборки).
//! От чего зависит: engine.rs (замок подписок, виды площадок), sub_state.rs, settings (Change), storage/journal.
//! Настройки: venue.quote_asset (по площадке) — только событие изменения.

use serde_json::Value;

use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::settings::live::Change;
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::engine::{Core, lk, rd};

/// Имя настройки котируемой монеты площадки.
const NAME: &str = "venue.quote_asset";

/// Изменение настройки: venue.quote_asset биржи изменилась — её подписка сбрасывается (следующая пересборка подписывает
/// заново по справочнику пар новой валюты), запись в журнал. Другие настройки и площадки DEX — ничего. Ошибок нет.
pub fn on_setting(core: &Core, c: &Change) {
    let Some(venue) = cex_of(core, c) else { return };
    lk(&core.inner.subs).invalidate(&venue);
    let text = |v: &Option<Value>| {
        v.as_ref()
            .and_then(Value::as_str)
            .unwrap_or("не задана")
            .to_string()
    };
    let msg = format!(
        "Котируемая монета сменилась: {} → {} — подписка поднимается заново по справочнику пар новой валюты \
         (решение 542)",
        text(&c.old),
        text(&c.new)
    );
    let core = core.clone();
    tokio::spawn(async move {
        core.inner
            .deps
            .log(Level::Info, "core.subscribe", Some(&venue.0), msg, None)
            .await;
    });
}

/// Биржа, чья venue.quote_asset изменилась. None — другая настройка, не область площадки или площадка не биржа.
/// Ошибок нет.
pub fn cex_of(core: &Core, c: &Change) -> Option<VenueId> {
    if c.name != NAME {
        return None;
    }
    let Scope::Venue(id) = &c.scope else {
        return None;
    };
    let venue = VenueId(id.clone());
    rd(&core.inner.kinds)
        .iter()
        .any(|(v, k)| v == &venue && *k == VenueKind::Cex)
        .then_some(venue)
}
