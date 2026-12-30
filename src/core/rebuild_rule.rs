//! Файл: core/rebuild_rule.rs
//! Что делает: какие настройки толкают пересборку справочника (вынесено из rebuild.rs решением 622 без изменений; путь
//! rebuild::retry_on прежний).
//! Кто вызывает: core/rebuild.rs (watch_settings), тесты.
//! От чего зависит: gateway/own_nets.rs. Настройки: только имена.

/// Настройки, от которых зависит справочник: их изменение — всегда толчок пересборки.
/// Имена своих сетей биржи (venue.bsc_network и gateway/own_nets.rs OTHER — Arbitrum, Base, Ethereum; решения 431, 585
/// п. 431 (з)) — не здесь, а в retry_on через own_nets::affects: новая сеть = одна правка в own_nets.rs.
const REGISTRY: [&str; 14] = [
    "coin.",
    "cex_cex.",
    "tax.",
    "hooks.",
    "venue.enabled",
    // Решение 214: биржа ↔ биржа у площадки.
    "venue.cex_cex",
    "venue.quote_asset",
    // Решение 770: список валют биржи — пары справочника. K пересборки не требует.
    "venue.quote_list",
    // И валюта сети: у биржи со списком она деньги, а не монета (quotes.rs).
    "dex.net_currency",
    "venue.symbols_stale_s",
    "dex.intermediate_",
    "dex.settlement_contract",
    // Решение 181: монеты для цены затрат — в подписке биржи (subscribe.rs).
    "venue.price_assets",
    // Решение 622: опечатка в тикере строки видна сразу (ticker_units_typo.rs).
    "venue.ticker_units",
];

/// Нужна ли пересборка после изменения настройки `name`: настройка справочника или есть неудавшаяся подписка.
/// Ошибок нет.
pub fn retry_on(name: &str, any_failed: bool) -> bool {
    any_failed
        || REGISTRY.iter().any(|p| name.starts_with(p))
        || crate::gateway::own_nets::affects(name)
}
