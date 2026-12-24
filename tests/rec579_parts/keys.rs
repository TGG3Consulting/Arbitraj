//! Файл: tests/rec579_parts/keys.rs (модуль бинарника записи tests/rec579.rs)
//! Что делает: решение 579, этап 2 (§11 проекта; Б1 критики реализации этапа 2) — БЕЛЫЙ список имён ключей сценария
//! записи (ARB_REC_SCENARIO): только то, что нужно шагам Т1а и Т6 (голова, темп узла, идентичность сети, якорь и газ,
//! вселенная одной фабрики V2, пределы перебора кругов, налоги); любой другой ключ — паника до первого запроса.
//! Сверх списка — явный запрет (защита на случай правки списка): адреса узлов и сокетов (`url`, `rpc`, `ws`),
//! `dex.angstrom_attestation_ws`, `*.slot_builders`, `*.trading`, книги и внешние источники (hanji, fermi, tokenlon,
//! ryze, gladius, raindex, hashflow, native_rfq, dexalot, airswap, zeroex, textile, epsilon, pancakex, keyed_price,
//! bopamm, propamm, angstrom), каналы, Telegram, уведомления, `*_backup`, исполнение циклов (`dex_dex.execute`).
//! Область «DEX» — одна, `dex.kind` = uniswap_v2 (§11: одна фабрика V2).
//! Обязательные из них — waits.rs REQUIRED (решение 616).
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
    // Решение 616: чего ждали циклы записи 19.12 (http.*, проверки, налоги) и что читает путь кругов и котировки.
    "http.timeout_ms",
    "http.body_idle_ms",
    "http.total_ms",
    "http.max_body_bytes",
    "hooks.recheck_interval_s",
    "hooks.allowed_groups",
    "hooks.max_impact_b_pct",
    "hooks.max_impact_c_pct",
    "venue.balance_events",
    "venue.ws_reconnect_pause_ms",
    "venue.bsc_network",
    "dex.quoter_check_s",
    "dex.quoter_max_diff_pct",
    "dex.quoter_parallel",
    "tax.retry_s",
    "tax.recheck_interval_s",
    "tax.max_age_s",
    "check.probe_usdt",
    "feed.max_block_age_ms",
    "bsc.node_background_share_pct",
    "bsc.receipts_max_lag_blocks",
    "bsc.receipts_reorg_depth",
    "bsc.receipts_ahead_blocks",
    "bsc.receipts_retry_ms",
    "bsc.receipts_stuck_reset_s",
    "bsc.receipts_total_ms",
    "bsc.receipts_max_body_bytes",
    "dex.verify_retry_s",
    "dex.verify_batch",
    "dex.load_batch",
    "dex.logs_block_batch",
    "dex.pool_load_retries",
    "dex.pools_per_sub",
    "dex.native_ticker",
    "dex.deadline_s",
    "dex.executor_deploy_version",
    "dex.router_mode",
    "dex.swap_mode",
    "dex.intermediate_enabled",
    "dex.intermediate_tokens",
    "dex.route_max_hops",
    "dex.route_max_paths",
    "dex.route_max_pools_per_edge",
    "dex.route_search_max_paths",
    "dex.route_paths_ttl_ms",
    "dex.depth_band_pct",
    "dex.depth_hysteresis_pct",
    "smart.max_splits",
    "smart.split_step_pct",
    "exec.dex_slippage_pct",
    "send.gas_price_markup_pct",
    "send.gas_limit_margin_pct",
    "send.deposit_confirmations",
    "dex_dex.min_profit_usd",
    "dex_dex.pairs_blocks_per_pass",
    "dex_dex.probe_input_base",
    "dex_dex.min_profit_base",
    "dex_dex.rank_max_cycles",
    "dex.shallow_pools_per_pair",
    // Цена газа и проба налогов.
    "dex.block_interval_ms",
    "send.tip_mode",
    "send.priority_fee_gwei",
    "send.max_fee_margin_pct",
    // Проба налогов и котировка обмена собирают разрешение ERC-20 (check/probe_approve.rs, wallet/approve.rs).
    "dex.approve_unlimited",
    "dex.approve_reset_tokens",
    "dex.permit2_expiration_s",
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

/// Точные имена, в которых запрещённая часть — не адрес: пауза переподключения, мс.
const NOT_ADDRESS: &[&str] = &["venue.ws_reconnect_pause_ms"];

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
    let banned = BANNED.iter().find(|b| name.contains(**b));
    if let Some(b) = banned.filter(|_| !NOT_ADDRESS.contains(&name)) {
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
