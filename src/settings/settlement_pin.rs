//! Файл: settings/settlement_pin.rs
//! Что делает: закреплённый оператором контракт расчётной монеты площадки DEX (dex.settlement_contract). Перенесено
//! из evm_profiles.rs без изменений (предел 200 строк, решение 585); пути evm_profiles::{settlement_contract,
//! uses_settlement_contract} сохранены реэкспортом.
//! Кто вызывает: core/{cash_same, settlement_market}.rs, replay/ctx.rs, venues/bsc_dex/{tokens, tokens_universe,
//! venue, connection_approve}.rs — через evm_profiles.
//! От чего зависит: settings/{store, scope, read}.rs.
//! Настройки: dex.settlement_contract [площадка DEX].

use super::{scope::Scope, store::Store};

pub fn uses_settlement_contract(s: &Store, venue: &str) -> bool {
    s.get_exact("dex.settlement_contract", &Scope::Venue(venue.into()))
        .is_some()
}

/// Только явно сохранённый оператором адрес. При новой установке адрес отсутствует.
pub fn settlement_contract(
    s: &Store,
    venue: &str,
    _chain: &str,
    _ticker: &str,
) -> Result<Option<alloy_primitives::Address>, String> {
    if !uses_settlement_contract(s, venue) {
        return Ok(None);
    }
    let at = super::read::At {
        venue: Some(venue),
        coin: None,
    };
    let addr = s
        .address("dex.settlement_contract", at)
        .map_err(|e| e.message)?;
    if addr.is_zero() {
        return Err("Нулевой адрес dex.settlement_contract".into());
    }
    Ok(Some(addr))
}
