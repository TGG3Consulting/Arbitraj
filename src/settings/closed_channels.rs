//! Файл: settings/closed_channels.rs
//! Что делает: решение 627 — каналы закрытой отправки покупок Ethereum (строители блоков): список id и «включён ли у площадки
//! закрытый путь». Нужен ядру, чтобы после перезапуска выяснить прерванную покупку; адаптер строителей — тем же списком.
//! Кто вызывает: core/restart_buy.rs, venues/bsc_dex/closed/builders.rs (way; тест равенства списков).
//! От чего зависит: evm_profiles.rs, store.rs. Настройки: channel.enabled [строитель]. Выключенного защитой только для покупок
//! (channel.off_for_buys, решение 667) здесь считаем включённым: прерванная покупка могла уйти до выключения.

use super::evm_profiles::{ETHEREUM_MAINNET, profile};
pub use super::snapshot::Way;
use super::{scope::Scope, store::Store};

/// Строители (venues/bsc_dex/closed/builders.rs ALL, в том же порядке).
pub const IDS: [&str; 5] = ["eth_titan", "eth_buildernet", "eth_quasar", "eth_eureka", "eth_bombora"];

/// Могла ли покупка этой площадки уйти закрытым путём: сеть Ethereum и включён хотя бы один строитель. Ошибок нет.
pub fn on(s: &Store, venue: &str) -> bool {
    let enabled = |id: &str| s.get_exact("channel.enabled", &Scope::Channel(id.into())).and_then(|v| v.as_bool()) == Some(true);
    profile(venue).is_some_and(|p| p.evm_chain_id == ETHEREUM_MAINNET) && IDS.into_iter().any(enabled)
}

/// Канал `scope` глазами покупок и кругов — одно чтение снимка настроек (snapshot.rs Way). Ошибок нет.
pub fn way(s: &Store, scope: &Scope) -> Way {
    s.cache.load().way(scope)
}
