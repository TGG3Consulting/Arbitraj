//! Файл: tests/rec579_parts/keys.rs (модуль бинарника записи tests/rec579.rs)
//! Что делает: решение 579, этап 2 (§11 проекта; Б1 критики реализации этапа 2) — БЕЛЫЙ список имён ключей сценария
//! записи (ARB_REC_SCENARIO): только то, что нужно шагам Т1а и Т6 (голова, темп узла, идентичность сети, якорь и газ,
//! вселенная одной фабрики V2, пределы перебора кругов, налоги); любой другой ключ — паника до первого запроса.
//! Сверх списка — явный запрет (защита на случай правки списка): адреса узлов и сокетов (`url`, `rpc`, `ws`),
//! `dex.angstrom_attestation_ws`, `*.slot_builders`, `*.trading`, книги и внешние источники (hanji, fermi, tokenlon,
//! ryze, gladius, raindex, hashflow, native_rfq, dexalot, airswap, zeroex, textile, epsilon, pancakex, keyed_price,
//! bopamm, propamm, angstrom), каналы, Telegram, уведомления, `*_backup`, исполнение циклов (`dex_dex.execute`).
//! Область «DEX» — одна, `dex.kind` = uniswap_v2 (§11: одна фабрика V2).
//! Кто вызывает: tests/rec579_parts/setup.rs.
//! От чего зависит: ничего.
//! Настройки: нет (список имён).

/// Ключи областей «площадка» и «система», допустимые в сценарии.
pub const AREA: &[&str] = &[
    // Идентичность сети и голова (Т1а).
    "dex.chain",
    "dex.evm_chain_id",
    "dex.gas_mode",
    "bsc.blocks_poll_ms",
    "feed.stale_after_ms",
    "bsc.node_http_rps",
    // Якорь, газ, Multicall3.
    "venue.quote_asset",
    "dex.settlement_contract",
    "dex.net_currency",
    "dex.native_wrapped",
    "dex.gas_ticker",
    "dex.multicall3",
    // Вселенная и перебор кругов (Т6).
    "dex_dex.enabled",
    "dex_dex.universe_batch",
    "dex_dex.universe_rps",
    "dex_dex.follow_wait_max_ms",
    "cpu.threads_max",
    "dex_dex.enum_max_branches",
    "dex_dex.enum_max_ms",
    "dex_dex.max_cycle_len",
    "dex_dex.max_cycles",
    "dex_dex.max_cycles_memory",
    "dex_dex.base_tokens",
    "dex_dex.size_step_usd",
    "dex.min_pool_liquidity_usd",
    "money.max_per_trade_usd",
    "tax.max_buy_pct",
    "tax.max_sell_pct",
];

/// Ключи области «DEX» (одна фабрика V2), допустимые в сценарии.
pub const DEX: &[&str] = &[
    "dex.kind",
    "dex.pool_enabled",
    "dex.factory",
    "dex.router",
    "dex.universal_router",
    "dex.universal_router_version",
    "dex.permit2",
    "dex.v2_fee_source",
    "dex.v2_fee_pct",
];

/// Части имён, запрещённые всегда (см. шапку).
const BANNED: &[&str] = &[
    "url",
    "rpc",
    "ws",
    "angstrom",
    "slot_builders",
    "trading",
    "hanji",
    "fermi",
    "tokenlon",
    "ryze",
    "gladius",
    "raindex",
    "hashflow",
    "native_rfq",
    "dexalot",
    "airswap",
    "zeroex",
    "textile",
    "epsilon",
    "pancakex",
    "keyed_price",
    "bopamm",
    "propamm",
    "channel.",
    "telegram.",
    "notify.",
    "_backup",
    "dex_dex.execute",
];

/// Что делает: допускает ключ сценария. Принимает: имя, область «DEX» ли. Возвращает: Err(причина) — не допускается.
pub fn admit(name: &str, dex_scope: bool) -> Result<(), String> {
    if let Some(b) = BANNED.iter().find(|b| name.contains(**b)) {
        return Err(format!(
            "{name}: запрещено ({b} — адрес вне прокси, книга или внешний источник)"
        ));
    }
    let list = if dex_scope { DEX } else { AREA };
    if !list.contains(&name) {
        return Err(format!(
            "{name}: нет в белом списке сценария записи (tests/rec579_parts/keys.rs)"
        ));
    }
    Ok(())
}
