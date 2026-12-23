//! Решение 586 (критика, п. 2) — таблица: место кода, где бот выдаёт approve (exec/*, KyberSwap) или требует готовое
//! разрешение (внешние источники с выключателем «X.trading»), → откуда берётся получатель и файл, где это читается.
//! Сверяет таблицу с кодом и с allow/used.rs — tests_sources.rs. Новое место approve без строки здесь роняет тест.
use Src::{Dex, Executor, Hashflow, Kyber, Pool, Venue};

/// Откуда получатель: настройка DEX или площадки (имя, файл чтения), пул реестра, исполнитель, вне настроек.
#[derive(Debug, Clone, Copy)]
pub enum Src {
    Dex(&'static str, &'static str),
    Venue(&'static str, &'static str),
    Pool,
    Executor,
    Hashflow,
    Kyber,
}

/// Файлы, где бот сам выдаёт approve (пути от venues/bsc_dex).
#[rustfmt::skip]
pub const APPROVE: &[(&str, &[Src])] = &[
    ("exec/aktionariat_plan.rs", &[Dex("dex.router", "exec/aktionariat_plan.rs")]),
    ("exec/ambient_plan.rs", &[Dex("dex.router", "exec/ambient_plan.rs")]),
    ("exec/angstrom_plan.rs", &[Dex("dex.router", "exec/angstrom_plan.rs")]),
    ("exec/antfarm_output_wallet.rs", &[Dex("dex.antfarm_output_wallet", "pools/antfarm_profile.rs")]),
    ("exec/antfarm_wallet.rs", &[Dex("dex.router", "exec/antfarm_wallet.rs")]),
    ("exec/aqua_plan.rs", &[Dex("dex.router", "exec/aqua_plan.rs"), Dex("dex.quoter", "exec/aqua_plan.rs")]),
    ("exec/balancer_v1_plan.rs", &[Dex("dex.router", "exec/balancer_v1_plan.rs")]),
    ("exec/bancor_legacy_plan.rs", &[Dex("dex.router", "exec/bancor_legacy_plan.rs")]),
    ("exec/bancor_v3_plan.rs", &[Dex("dex.router", "exec/bancor_v3_plan.rs"), Dex("dex.bancor_roles", "pools/bancor_v3.rs")]),
    ("exec/basestonk_plan.rs", &[Dex("dex.router", "exec/basestonk_plan.rs"), Dex("dex.launch_roles", "pools/launch_keys.rs")]),
    ("exec/bundle.rs", &[Dex("dex.permit2", "exec/bundle.rs"), Dex("dex.universal_router", "exec/bundle.rs"),
        Dex("dex.router", "pools/deltaswap.rs"), Dex("dex.quoter", "pools/deltaswap.rs")]),
    ("exec/bundles_plan.rs", &[Dex("dex.quoter", "exec/bundles_plan.rs"), Dex("dex.router", "exec/bundles_plan.rs")]),
    ("exec/carbon_direct.rs", &[Dex("dex.factory", "exec/carbon_direct.rs"), Dex("dex.router", "exec/carbon_direct.rs")]),
    ("exec/cycle_exec.rs", &[Executor]),
    ("exec/dagrow_wallet.rs", &[Dex("dex.router", "pools/dagrow.rs"), Pool]),
    ("exec/defiplaza_plan.rs", &[Dex("dex.router", "exec/defiplaza_plan.rs"), Dex("dex.factory", "exec/defiplaza_plan.rs")]),
    ("exec/ekubo_v2_direct.rs", &[Dex("dex.quoter", "exec/ekubo_v2_direct.rs")]),
    ("exec/executor/dry.rs", &[Executor]),
    ("exec/executor/mod.rs", &[Executor]),
    ("exec/fluid_lite_plan.rs", &[Dex("dex.router", "exec/fluid_lite_plan.rs")]),
    ("exec/fluid_plan_build.rs", &[Dex("dex.router", "exec/fluid_lite_plan.rs"), Dex("dex.router", "exec/motoswap_plan.rs")]),
    ("exec/flux_eth_plan.rs", &[Dex("dex.permit2", "exec/flux_eth.rs"), Dex("dex.universal_router", "exec/flux_eth.rs"),
        Dex("dex.router", "exec/flux_eth.rs")]),
    ("exec/fork_swap.rs", &[Dex("dex.router", "pools/deltaswap.rs"), Dex("dex.quoter", "pools/deltaswap.rs")]),
    ("exec/frax_direct.rs", &[Dex("dex.quoter", "pools/fraxswap.rs")]),
    ("exec/integral_plan.rs", &[Dex("dex.router", "exec/integral_plan.rs"), Dex("dex.quoter", "pools/integral_size.rs")]),
    ("exec/llamma_plan.rs", &[Dex("dex.router", "exec/llamma_plan.rs")]),
    ("exec/mars_plan.rs", &[Dex("dex.router", "quote/router_pricing.rs")]),
    ("exec/mint_club_direct.rs", &[Dex("dex.factory", "exec/mint_club_direct.rs"), Dex("dex.router", "exec/mint_club_binding.rs")]),
    ("exec/mooniswap_plan.rs", &[Dex("dex.router", "exec/mooniswap_plan.rs")]),
    ("exec/motoswap_plan.rs", &[Dex("dex.router", "exec/motoswap_plan.rs"), Dex("dex.quoter", "exec/motoswap_plan.rs")]),
    ("exec/o1_plan.rs", &[Dex("dex.router", "exec/o1_plan.rs")]),
    ("exec/pendle_wallet.rs", &[Dex("dex.router", "pools/pendle_module.rs")]),
    ("exec/plan.rs", &[Dex("dex.permit2", "exec/plan.rs"), Dex("dex.universal_router", "exec/plan.rs")]),
    ("exec/prop_plan.rs", &[Dex("dex.quoter", "exec/prop_plan.rs"), Dex("dex.router", "exec/prop_plan.rs")]),
    ("exec/ranges_wallet.rs", &[Dex("dex.permit2", "exec/ranges_wallet.rs"), Dex("dex.quoter", "exec/ranges_wallet.rs")]),
    ("exec/registered_v3_wallet.rs", &[Dex("dex.router", "pools/registered_router.rs"), Dex("dex.v3_native_router", "pools/registered_router.rs"),
        Dex("dex.universal_router", "pools/slipstream_ur.rs"), Dex("dex.permit2", "pools/slipstream_ur.rs")]),
    ("exec/rubicon_plan.rs", &[Dex("dex.router", "exec/rubicon_plan.rs")]),
    ("exec/safeswap_wallet.rs", &[Dex("dex.router", "exec/safeswap_wallet.rs"), Dex("dex.quoter", "exec/safeswap_wallet.rs")]),
    ("exec/solidly_direct.rs", &[Dex("dex.router", "exec/solidly_direct.rs"), Dex("dex.router", "pools/ammalgam_step.rs")]),
    ("exec/stabull_plan.rs", &[Dex("dex.router", "exec/stabull_plan.rs"), Dex("dex.quoter", "exec/stabull_plan.rs"), Pool]),
    ("exec/temple_wallet.rs", &[Dex("dex.router", "exec/temple_wallet.rs")]),
    ("exec/uniswap_v1_plan.rs", &[Dex("dex.router", "exec/uniswap_v1_plan.rs"), Pool]),
    ("exec/universal.rs", &[Venue("smart.permit2", "exec/universal.rs"), Venue("smart.universal_router", "exec/universal.rs")]),
    ("exec/vista_direct.rs", &[Dex("dex.router", "quote/vista_pricing.rs"), Dex("dex.quoter", "quote/vista_pricing.rs")]),
    ("exec/white_direct.rs", &[Dex("dex.router", "exec/white_direct.rs"), Dex("dex.vault", "exec/vault_direct.rs")]),
    ("exec/yield_basis_plan.rs", &[Dex("dex.router", "exec/yield_basis_plan.rs")]),
    ("../kyberswap/trade.rs", &[Kyber]),
];

/// Внешние источники с выключателем «X.trading»: разрешение их кассе или своему модулю даёт человек.
#[rustfmt::skip]
pub const TRADING: &[(&str, &[Src])] = &[
    ("airswap", &[Venue("airswap.contracts", "airswap/profile.rs")]),
    ("dexalot", &[Venue("dexalot.roles", "dexalot/profile.rs")]),
    ("epsilon", &[Venue("epsilon.contracts", "epsilon/profile.rs"), Venue("epsilon.openocean_contracts", "epsilon/ocean_role.rs")]),
    ("fermi", &[Venue("fermi.executor", "fermi/slot_config.rs"), Venue("bopamm.roles", "fermi/bopamm_profile.rs")]),
    ("gladius", &[Venue("gladius.roles", "gladius/profile.rs")]),
    ("hanji", &[Venue("hanji.executor", "hanji/execute.rs")]),
    ("hashflow", &[Hashflow]),
    ("native_rfq", &[Venue("native_rfq.roles", "native_rfq/profile.rs")]),
    ("pancakex", &[Venue("pancakex.contracts", "pancakex/profile.rs")]),
    ("raindex", &[Venue("raindex.books", "raindex/profile.rs")]),
    // Swaap и Renegade — общая папка rfq_api, имена настроек — литералами в её mod.rs (Kind::keys).
    ("renegade", &[Venue("renegade.roles", "rfq_api/mod.rs")]),
    ("ryze", &[Venue("ryze.router", "ryze/deployment.rs")]),
    ("swaap", &[Venue("swaap.roles", "rfq_api/mod.rs")]),
    ("textile", &[Venue("textile.contracts", "textile/profile.rs")]),
    ("tokenlon", &[Venue("tokenlon.contracts", "tokenlon/roles.rs")]),
    ("tristero", &[Venue("tristero.contracts", "tristero/mod.rs")]),
    ("zeroex", &[Venue("zeroex.wallet", "zeroex/profile.rs")]),
];

/// Файлы, где те же функции или approve есть, но разрешение не отправляется: сами функции, отзыв (approve 0), оценка газа
/// и симуляция проб — вызовы уходят только в eth_call / eth_simulateV1.
#[rustfmt::skip]
pub const NOT_SENT: &[&str] = &[
    "allow/revoke.rs", "wallet/approve.rs",
    "quote/approve_gas.rs", "quote/v2_wallet_sim.rs",
    "check/brokerbot_funding.rs", "check/carbon_probe.rs", "check/market_probe.rs", "check/native_probe_exec.rs", "check/pass_calls.rs",
    "check/probe_calls.rs", "check/probe_exec.rs", "check/registered_v3.rs", "check/surge_probe.rs", "check/vista_probe.rs",
    "pools/antfarm_probe_wallet.rs",
];
