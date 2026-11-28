//! Файл: core/transit_scope.rs
//! Что делает: аудит ядра Base/Ethereum (28.11.2026) — область настроек времени в пути (profit.transit_mode,
//! profit.transit_manual_s, profit.transit_auto_after). Раньше — всегда площадка-источник перевода (решение 51): для
//! перевода биржа → DEX Base бралось значение биржи, подобранное по переводам BSC. Теперь у монеты не сети по умолчанию
//! (Asset.chain = Some, решение 430) — значение, заданное ровно в области площадки DEX этой сети (base_dex, eth_dex;
//! chain::dex_of_asset); там не задано — прежняя область (площадка-источник, с её откатом к системе). Монеты сети по
//! умолчанию (BSC) — как раньше. История переводов уже ведётся по сети (transit_source.rs pair_mean).
//! Кто вызывает: core/transit.rs (seconds_from; record — обрезка ряда тем же порогом), core/transit_source.rs (note — область в тексте хронологии).
//! От чего зависит: core/chain.rs (dex_of_asset), settings (get_exact).
//! profit.transit_credit_s — то же правило, прежняя область — площадка-получатель (вызывающий передаёт её как `from`).
//! Настройки: profit.transit_mode, profit.transit_manual_s, profit.transit_auto_after, profit.transit_credit_s (только
//! читает область).

use crate::core::types::{Asset, VenueId};
use crate::settings::scope::Scope;

use super::engine::Core;

/// Что делает: область, из которой читается настройка времени в пути `key` перевода монеты с площадки `from`.
/// Принимает: ядро, монету, площадку-источник, имя настройки. Возвращает: Scope::Venue(DEX сети монеты), если монета не сети по умолчанию и там значение задано
/// ровно; иначе Scope::Venue(площадка-источник). Ошибок нет: DEX сети не определить — прежняя область.
pub fn scope(core: &Core, asset: &Asset, from: &VenueId, key: &str) -> Scope {
    let from = Scope::Venue(from.0.clone());
    if asset.chain.is_none() {
        return from;
    }
    match super::chain::dex_of_asset(core, asset) {
        Ok(dex) => {
            let at = Scope::Venue(dex.0);
            if core.inner.deps.settings.get_exact(key, &at).is_some() {
                at
            } else {
                from
            }
        }
        Err(_) => from,
    }
}

/// Что делает: имя площадки области (для текста хронологии: «profit.transit_manual_s[площадка]»). Принимает: область.
/// Возвращает: имя площадки; не площадка — ключ области. Ошибок нет.
pub fn venue_name(s: &Scope) -> String {
    match s {
        Scope::Venue(v) => v.clone(),
        other => other.to_key(),
    }
}
