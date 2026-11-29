//! Файл: venues/bsc_dex/connection_inherit.rs
//! Что делает: аудит settle-node п. 8 — часть «Проверить подключение» площадки DEX «Значения из общей области»: какие
//! настройки площадки DEX (каталог: области «вся система» и «площадка», читает площадка DEX — .dex_venue()) у этой
//! площадки своего значения не имеют и действуют значением всей системы (bsc.node_stall_alert_s, bsc.blocks_poll_ms,
//! bsc.receipts_* и т. п. — общие с BSC, если у Base/Ethereum не заданы). Механизм чтения (Store::resolve: площадка →
//! вся система; адреса узла у площадки с изолированным транспортом — только свои, evm_profiles::local_only) не
//! меняется — часть только показывает, откуда значение. Сведение, не проверка: на «Подключено» не влияет.
//! Кто вызывает: connection.rs (check).
//! От чего зависит: settings/catalog (all), settings/schema (ScopeKind, VenueFor), settings/evm_profiles.rs
//! (local_only, isolated_transport), ctx.rs.
//! Настройки: читает каталог, своих настроек нет.

use crate::settings::catalog;
use crate::settings::evm_profiles;
use crate::settings::schema::{ScopeKind, VenueFor};
use crate::settings::scope::Scope;

use super::ctx::Ctx;

/// Что делает: сведение «значения из общей области». Принимает: окружение. Возвращает: Ok(текст) — всегда (сведение):
/// «нет — все значения свои или не заданы» или список «имя = значение» унаследованных. Ошибок нет.
pub fn check(ctx: &Ctx) -> Result<String, String> {
    let s = &ctx.settings;
    let id = ctx.place.id;
    let own = Scope::Venue(id.to_string());
    let isolated = evm_profiles::isolated_transport(s, id);
    let mut inherited: Vec<String> = catalog::all()
        .filter(|d| {
            d.venue_for == VenueFor::Dex
                && d.scopes.contains(&ScopeKind::Global)
                && d.scopes.contains(&ScopeKind::Venue)
        })
        .filter(|d| s.get_exact(d.name, &own).is_none())
        // Адреса узла площадки с изолированным транспортом общим значением не читаются (Store::resolve).
        .filter(|d| !(isolated && evm_profiles::local_only(d.name)))
        .filter_map(|d| {
            s.get_exact(d.name, &Scope::Global)
                .map(|v| format!("{} = {v}", d.name))
        })
        .collect();
    inherited.sort();
    if inherited.is_empty() {
        return Ok(format!(
            "нет — у площадки {id} все значения свои или не заданы"
        ));
    }
    Ok(format!(
        "у площадки {id} своего значения нет, действует значение всей системы ({}): {}",
        inherited.len(),
        inherited.join(", ")
    ))
}
