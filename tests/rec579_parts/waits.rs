//! Файл: tests/rec579_parts/waits.rs (модуль бинарника записи tests/rec579.rs)
//! Что делает: решение 616 — запись не висит в ожидании настройки. До первого запроса: missing — каких обязательных
//! ключей (REQUIRED) нет в сценарии, списком. По ходу: слушает живой поток временного журнала; цикл бота
//! написал «… ждёт настройку: …» (settings/wait.rs until_ok) — за SETTLE собираются остальные ожидания, список
//! печатается, процесс завершается с кодом 2. Прочие «Не задана настройка …» запись не останавливают — печатаются по
//! одному разу. Ожидания, не нужные шагам, — в поле сценария `unset_ok` (имена настроек).
//! Кто вызывает: tests/rec579.rs (watch), tests/rec579_parts/setup.rs (missing).
//! От чего зависит: arb::storage::journal (Entry).
//! Настройки: нет.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::broadcast::{Receiver, error::RecvError};

use arb::storage::journal::Entry;

/// Сколько собирать остальные ожидания после первого.
const SETTLE: Duration = Duration::from_secs(3);

/// Решение 616: без них шаги записи ждут или стоят (settings_wait::until_ok, ctx.rs limits, receipts_step.rs,
/// receipts_io.rs, universe_ready.rs why_not) — запись не начинается, список недостающих печатается сразу весь.
pub const REQUIRED: &[&str] = &[
    "dex.chain",
    "dex.evm_chain_id",
    "dex.gas_mode",
    "bsc.blocks_poll_ms",
    "feed.stale_after_ms",
    "bsc.node_http_rps",
    "venue.quote_asset",
    "dex.settlement_contract",
    "dex.native_wrapped",
    "dex.multicall3",
    "dex_dex.enabled",
    "dex_dex.universe_batch",
    "dex_dex.universe_rps",
    "dex_dex.follow_wait_max_ms",
    "dex_dex.enum_max_branches",
    "dex_dex.enum_max_ms",
    "dex_dex.max_cycle_len",
    "dex_dex.max_cycles",
    "dex_dex.max_cycles_memory",
    "money.max_per_trade_usd",
    "http.timeout_ms",
    "http.body_idle_ms",
    "http.total_ms",
    "http.max_body_bytes",
    "hooks.recheck_interval_s",
    "venue.balance_events",
    "venue.ws_reconnect_pause_ms",
    "dex.quoter_check_s",
    "dex.quoter_max_diff_pct",
    "tax.retry_s",
    "tax.recheck_interval_s",
    "check.probe_usdt",
    "feed.max_block_age_ms",
    "bsc.receipts_max_lag_blocks",
    "bsc.receipts_reorg_depth",
    "bsc.receipts_ahead_blocks",
    "bsc.receipts_retry_ms",
    "bsc.receipts_total_ms",
    "bsc.receipts_max_body_bytes",
    "dex.verify_retry_s",
    "dex.pools_per_sub",
    "dex.block_interval_ms",
    "send.tip_mode",
    "send.priority_fee_gwei",
    "send.max_fee_margin_pct",
    "dex.approve_unlimited",
    "dex.kind",
    "dex.pool_enabled",
    "dex.factory",
    "dex.v2_fee_source",
    "dex.v2_fee_pct",
];

/// Что делает: обязательные ключи (REQUIRED), которых нет среди `have`. Возвращает: имена по порядку. Ошибок нет.
pub fn missing(have: &[String]) -> Vec<&'static str> {
    REQUIRED
        .iter()
        .copied()
        .filter(|k| !have.iter().any(|h| h == k))
        .collect()
}

/// Что делает: сторож ожиданий (см. шапку) до закрытия потока. Принимает: поток журнала, сценарий. Ошибок нет.
pub async fn watch(mut rx: Receiver<Entry>, scenario: Value) {
    let ok: Vec<String> = scenario["unset_ok"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let mut told = BTreeSet::new();
    let mut stop = BTreeSet::new();
    let mut until: Option<tokio::time::Instant> = None;
    loop {
        let end = async {
            match until {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = end => {
                println!("ЗАПИСЬ ОСТАНОВЛЕНА: циклы ждут настройки, которых нет в сценарии:");
                for m in &stop {
                    println!("  {m}");
                }
                std::process::exit(2);
            }
            e = rx.recv() => {
                let m = match e {
                    Ok(e) => e.message,
                    Err(RecvError::Lagged(n)) => {
                        println!("журнал записи: пропущено записей {n}");
                        continue;
                    }
                    Err(RecvError::Closed) => return,
                };
                let waits = m.contains("ждёт настройку");
                if !(waits || m.contains("Не задана настройка")) || ok.iter().any(|k| m.contains(k.as_str())) {
                    continue;
                }
                if waits {
                    until.get_or_insert_with(|| tokio::time::Instant::now() + SETTLE);
                    stop.insert(m);
                } else if told.insert(m.clone()) {
                    println!("не задано (запись идёт): {m}");
                }
            }
        }
    }
}
