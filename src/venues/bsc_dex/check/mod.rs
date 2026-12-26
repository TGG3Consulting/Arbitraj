//! Файл: venues/bsc_dex/check/mod.rs
//! Что делает: проверки монет и пулов (решения 30, 32): налоги покупки/продажи/перевода пробным обменом
//! (eth_simulateV1), газ обмена, влияние крючков V4 группы B/C (квотер против математики), циклы перепроверки.
//! Торговли нет, пока проверка не завершена.
//! Кто вызывает: pools/market.rs (запуск циклов), mod.rs (recheck_coins), quote/* (итоги).
//! От чего зависит: ctx.rs, node/*, pools/*, quote/*, exec/calls.rs.
//! Настройки: tax.*, hooks.*, check.probe_usdt, dex.quoter_check_s, dex.quoter_max_diff_pct, dex.deadline_s,
//! money.max_per_trade_usd (сумма сверки с квотером, решение 261).

pub mod asset_chain;
pub mod cycle;
pub mod deal_taxes;
pub mod emitter;
pub mod fresh;
pub mod hook_batch;
pub mod hook_batch_parse;
pub mod hook_batch_read;
pub mod hook_code;
pub mod hook_fold;
pub mod hook_news;
pub mod hook_points;
pub mod hook_read;
pub mod hook_store;
pub mod hook_trim;
pub mod hook_watch;
pub mod hooks_head;
pub mod hooks_judge;
pub mod hooks_probe;
pub mod hooks_refine;
/// Монета пробы из другого пула у видов с обменом от кошелька (решение 687, дополнение).
mod loan_probe;
mod market_probe;
mod brokerbot_probe;
mod brokerbot_funding;
mod registered_v3;
pub mod memory_proof;
pub mod memory_proof_rules;
pub mod native_probe;
pub mod newest;
pub mod native_probe_exec;
pub mod pass_calls;
pub mod pass_clock;
pub mod pass_cycle;
pub mod pass_flash;
pub mod pass_judge;
pub mod pass_pool;
pub mod pass_probe;
pub mod facts_disk;
pub mod facts_gas;
pub mod facts_hashes;
pub mod facts_merge;
pub mod facts_record;
pub mod facts_restore;
pub mod facts_use;
pub mod facts_writer;
pub mod pool_facts_store;
pub mod probe_asks;
pub mod probe_order;
pub mod probe_pools;
pub mod probe_parallel;
pub mod probe_want;
pub mod pool_taxes;
pub mod probe;
mod probe_approve;
pub mod probe_buy;
pub mod probe_calls;
pub mod probe_exec;
pub mod probe_fail;
mod probe_note; // решение 687
pub mod probe_tiny;
pub mod quoter_amount;
pub mod quoter_batch;
pub mod quoter_batch_rules;
pub mod quoter_block;
pub mod quoter_compare;
pub mod quoter_cycle;
// Решение 560: комиссия пары V2 по ответу роутера своей DEX — доказательство перед паузой сверки.
pub mod quoter_favour;
pub mod quoter_fee;
pub mod quoter_fee_batch;
pub mod quoter_fee_pair;
pub mod quoter_fee_router;
pub mod quoter_fee_rule;
pub mod quoter_fee_sums;
pub mod quoter_known;
pub mod quoter_memory_fix;
pub mod quoter_memory_note;
pub mod quoter_noblock;
pub mod quoter_one;
pub mod quoter_order;
pub mod quote_label;
pub mod quoter_pause;
pub mod quoter_pause_text;
pub mod quoter_reprobe;
pub mod quoter_shallow;
pub mod quoter_side;
pub mod quoter_sides;
pub mod quoter_tally;
pub mod quoter_verdict;
pub mod quoter_verify;
pub mod recheck;
pub mod recheck_queue;
pub mod reprobe_rule;
pub mod revert_data;
pub mod router_scan;
pub(super) mod router_scan_book;
pub mod router_swap;
pub mod service_tax;
pub mod service_tax_calls;
pub mod source_uni; // решение 640-б
pub mod sim_base;
pub mod simulate;
pub mod state;
pub mod state_583;
pub mod state_facts;
pub mod state_peer;
pub mod tax_age_due;
pub mod tax_asks;
pub mod tax_cycle;
pub mod tax_cycle_steps;
pub mod tax_deep;
pub mod tax_extra;
pub mod tax_pass;
pub mod tax_pass_apply;
pub mod tax_progress;
pub mod tax_wait;
pub mod tax_wallet;
pub mod taxes;
pub mod taxes_one;
pub mod taxes_util;
pub mod v2_fee_proof;
mod surge_probe;
mod vista_probe;
mod carbon_probe;
