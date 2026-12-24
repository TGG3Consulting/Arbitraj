//! Файл: settings/closed_channels.rs
//! Что делает: решение 627 — каналы закрытой отправки покупок Ethereum (строители блоков): список id и «включён ли у площадки
//! закрытый путь». Нужен ядру, чтобы после перезапуска выяснить прерванную покупку; адаптер строителей — тем же списком.
//! Там же — «это невход закрытой транзакции» по ошибке: газ не потрачен, ошибкой подряд он не считается.
//! Кто вызывает: core/{restart_buy, cycle_errors}.rs, venues/bsc_dex/closed/builders.rs (тест равенства списков).
//! От чего зависит: evm_profiles.rs, store.rs. Настройки: channel.enabled [строитель].

use super::evm_profiles::{ETHEREUM_MAINNET, profile};
use super::{scope::Scope, store::Store};
use crate::gateway::errors::{ErrorCode, GatewayError};

/// Строители (venues/bsc_dex/closed/builders.rs ALL, в том же порядке).
pub const IDS: [&str; 5] = ["eth_titan", "eth_buildernet", "eth_quasar", "eth_eureka", "eth_bombora"];

/// Могла ли покупка этой площадки уйти закрытым путём: сеть Ethereum и включён хотя бы один строитель. Ошибок нет.
pub fn on(s: &Store, venue: &str) -> bool {
    let enabled = |id: &str| s.get_exact("channel.enabled", &Scope::Channel(id.into())).and_then(|v| v.as_bool()) == Some(true);
    profile(venue).is_some_and(|p| p.evm_chain_id == ETHEREUM_MAINNET) && IDS.into_iter().any(enabled)
}

/// Закрытая транзакция не вошла в блок: сеть Ethereum, «не вошла», каналы — только строители (пусто — отказали все).
/// Ошибок нет.
pub fn missed(venue: &str, e: &GatewayError) -> bool {
    let closed = |c: &String| IDS.contains(&c.as_str());
    profile(venue).is_some_and(|p| p.evm_chain_id == ETHEREUM_MAINNET)
        && e.code == ErrorCode::TxNotIncluded
        && e.tx.as_ref().is_some_and(|t| t.channels.iter().all(closed))
}
