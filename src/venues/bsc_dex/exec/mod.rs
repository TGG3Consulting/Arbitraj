//! Файл: venues/bsc_dex/exec/mod.rs
//! Что делает: исполнение обмена на DEX — прямой обмен в одном пуле через Universal Router своей DEX
//! (V2, V3, V4) с проверкой реально полученного баланса в той же транзакции, разрешения Permit2, сделка целиком.
//! Сухая сделка DEX (решение 121, C4) — dry_swap.rs: сборка как для сделки и симуляция без отправки.
//! Свой контракт-исполнитель ArbExecutor (решение 122, часть X) — executor/: одна транзакция по пулам разных DEX.
//! Кто вызывает: check/probe.rs, mod.rs (trade), venue.rs (dex_dry_swap).
//! От чего зависит: node/abi_dex.rs, pools/*. Настройки: dex.router, dex.deadline_s.

pub mod approve_seen;
pub mod balance_fact;
pub mod balance_read;
pub mod bundle;
pub mod bundle_native;
pub mod bundle_notify;
pub mod bundle_rebuild;
pub mod bundle_ref;
pub mod bundle_send;
pub mod bundle_sim;
pub mod bundle_trade;
pub mod chain;
/// Решение 584 (A1): команды шага с нативным Uniswap V4 (ворота UR, обычный шаг — прежняя команда).
pub mod chain_native;
pub mod chain_tx;
pub mod cycle_bundle;
pub mod cycle_bundle_trade;
pub mod cycle_dry;
pub mod cycle_dry_flash;
pub mod cycle_exec;
pub mod cycle_flash;
pub mod cycle_flash_send;
pub mod cycle_gas;
pub mod cycle_gate;
pub mod cycle_ref;
pub mod cycle_segment;
pub mod cycle_steps;
pub mod cycle_trade;
pub(super) mod delta_direct;
pub(super) mod sectorone;
pub(super) mod umbrae;
#[cfg(test)]
mod umbrae_tests;
pub(super) mod vault_direct;
pub(super) mod ekubo_v2_direct;
pub(super) mod ekubo_v2_fact;
pub(super) mod signed_call;
pub(super) mod erc20_measure;
pub(super) mod maverick_two_wire;
pub(in crate::venues::bsc_dex) mod registered_v3_wallet;
mod v3_router02;
pub(in crate::venues::bsc_dex) mod solidly_router_wallet;
#[cfg(test)]
mod solidly_clone_tests;
pub(super) mod carbon_binding;
pub(super) mod carbon_wire;
pub(super) mod carbon_direct;
pub(super) mod carbon_fact;
pub(super) mod mars_wallet;
pub(super) mod mars_plan;
mod balancer_v1_abi;
pub(super) mod bancor_legacy_wallet;
mod aktionariat_graph;
pub(super) mod aktionariat_plan;
pub(super) mod aktionariat_wallet;
pub(super) mod bancor_legacy_plan;
pub(super) mod ambient_wallet;
pub(super) mod ambient_plan;
pub(super) mod fluid_lite_wallet;
pub(in crate::venues::bsc_dex) mod fluid_lite_hop;
pub(super) mod fluid_lite_plan;
mod fluid_plan_build;
mod fluid_lite_fill;
pub(super) mod llamma_wallet;
pub(super) mod llamma_plan;
pub(super) mod mooniswap_wallet;
pub(super) mod motoswap_wallet;
pub(super) mod motoswap_plan;
pub(super) mod defiplaza_wallet;
pub(super) mod yield_basis_wallet;
pub(super) mod balancer_v1_wallet;
pub(super) mod mooniswap_plan;
pub(super) mod defiplaza_plan;
pub(super) mod yield_basis_plan;
pub(super) mod yield_basis_requote;
pub(super) mod balancer_v1_plan;
mod bancor_v3_abi;
pub(super) mod bancor_v3_wallet;
pub(super) mod bancor_v3_plan;
pub(super) mod uniswap_v1_wallet;
pub(super) mod uniswap_v1_plan;
pub(super) mod rubicon_wallet;
pub(super) mod rubicon_plan;
pub(super) mod prop_wallet;
pub(super) mod prop_abi;
pub(super) mod prop_plan;
#[cfg(test)]
mod euler_wallet_tests;
pub(super) mod euler_wallet;
pub(super) mod stabull_wallet;
mod ammalgam_receipt;
pub(super) mod empire_wallet;
pub(super) mod shiba_payment;
mod shiba_return;
mod shiba_executor;
#[cfg(test)]
mod aqua_tests;
pub(super) mod aqua_wallet;
mod aqua_graph;
pub(super) mod aqua_plan;
pub(super) mod angstrom_wallet;
pub(super) mod angstrom_plan;
pub(super) mod basestonk_plan;
pub(super) mod basestonk_wallet;
pub(super) mod stabull_plan;
pub(super) mod integral_wallet;
pub(super) mod integral_plan;
pub(super) mod dagrow_wallet;
pub(super) mod bundles_wallet;
#[cfg(test)]
mod bundles_wallet_tests;
pub(super) mod bundles_plan;
#[cfg(test)]
mod dagrow_wallet_tests;
pub(super) mod temple_wallet;
pub(super) mod safeswap_wallet;
mod algebra_wallet;
pub(crate) mod degen_router;
pub(super) mod pendle_wallet;
pub(super) mod o1_wallet;
pub(super) mod flux_eth;
pub(super) mod ranges_wallet;
pub(super) mod flux_eth_plan;
#[cfg(test)]
mod flux_eth_tests;
mod o1_plan;
#[cfg(test)]
mod o1_wallet_tests;
pub(super) mod antfarm_wallet;
pub(super) mod antfarm_output_wallet;
#[cfg(test)]
mod temple_wallet_tests;
#[cfg(test)]
mod pendle_wallet_tests;
pub(super) mod mint_club_wire;
pub(super) mod mint_club_fact;
pub(super) mod mint_club_direct;
pub(super) mod mint_club_binding;
pub mod dry_build;
pub mod dry_build_once;
pub mod dry_checks;
pub mod dry_fund;
pub mod dry_fund_gather;
pub mod dry_fund_holder;
pub mod dry_judge;
pub mod dry_paths;
pub mod dry_sim;
pub mod dry_size;
pub mod dry_surplus;
pub mod dry_surplus_cut;
pub mod dry_surplus_tail;
pub mod dry_swap;
pub(crate) mod atomic_tip;
/// Решение 584 (Д4): фоновые сверки кода роутера и исполнителя v7 — перед ордером новых запросов нет.
pub mod native_warm;
pub(crate) mod ur_tip;
/// Решение 584, дополнение И (Н-И1): какие шаги плана UR пропускает встроенная оплата чаевых (нативные группы).
pub(crate) mod ur_tip_native;
pub mod executor;
mod deploy_unknown;
pub mod flash;
pub mod module; // Решение 610: размещение модулей рынка.
pub mod flash_fact;
pub mod exit_gap;
pub mod exit_quote;
pub mod exit_tax;
pub mod fill;
pub mod fork_swap;
pub(super) mod frax_direct;
pub mod gas_fund;
pub mod hook_drive;
pub mod hook_trade;
pub mod leg_min;
pub mod live;
pub mod live_hops;
pub mod native;
pub mod native_exec;
pub(super) mod oasis_direct;
pub mod op_label;
pub mod restart_row;
pub mod order;
pub mod permit2_err;
pub mod plan;
pub mod pool_cond;
pub mod pool_cond_check;
pub mod pool_cond_decode;
pub mod pool_cond_read;
pub mod pool_cond_row;
pub mod pool_cond_stat;
pub mod pool_cond_stat_store;
pub mod pool_cond_topics;
pub mod preapprove;
pub mod precheck;
pub mod precheck_quoter;
pub mod precheck_sim;
pub mod presell;
pub mod presell_credit;
pub(super) mod presell_warm;
mod presell_getter;
mod presell_layout;
pub mod presell_slot;
pub mod presell_slot_find;
pub mod quoter_favour;
pub mod quoter_refetch;
pub mod quoter_refetch_check;
pub mod quoter_refetch_ekubo;
pub mod quoter_refetch_note;
pub mod quoter_refetch_proof;
pub(super) mod market_plan;
mod market_call;
pub(super) mod market_approval;
pub(super) mod market_receipt;
pub mod result;
pub mod settlement_swap;
pub(super) mod settlement_unsent;
#[cfg(test)]
mod settlement_unsent_tests;
pub mod replace;
pub mod single_rebuild;
pub mod smart_legs;
pub mod solidly_direct;
pub mod solidly_gate;
pub mod ledger_exec;
pub mod swap_ctx;
pub mod swap_rebuild;
pub mod swap_send;
pub mod swap_v2v3;
pub mod swap_v4;
/// Решение 584 (A1): четыре клетки команд Universal Router для нативной currency0 (Permit2 / UNWRAP / V4_SWAP / WRAP).
pub mod swap_v4_native;
pub mod tip_cycle;
pub mod tip_judge;
pub mod tip_pick;
pub mod tip_state;
pub mod tip_state_store;
pub mod trade;
pub mod trade_direct;
pub mod trade_direct_prep;
pub mod trade_hooks;
pub mod trade_probe;
pub mod trade_probe_plan;
pub mod trade_smart;
pub mod tx_fee;
pub mod txs;
pub mod universal;
pub mod ur;
pub mod ur_remeasure;
pub mod ur_short;
pub mod verify_gate;
pub(super) mod vista_direct;
pub(crate) mod vista_fact;
mod vista_gate;
#[cfg(test)]
mod vista_receipt_tests;
pub(crate) mod vista_wire;
pub(super) mod white_direct;
mod variant_send;

pub(in crate::venues::bsc_dex) mod direct_claim;
