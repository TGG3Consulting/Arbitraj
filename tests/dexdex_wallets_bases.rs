//! Файл: tests/dexdex_wallets_bases.rs
//! Что делает: суд С-8-2 (review-8, Н-2, Н-3) на записанных ответах balanceOf своего узла BSC
//! (tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json: USDT кошелька 1 000 и нулевой ответ):
//! (1) Н-2, П2-1 — разбор пачки Multicall3 по кошелькам (quote/cycle_held.rs by_wallet): сбой пары «кошелёк, база»
//!     пропускает только пару, база без ответа у всех названа; не прочитан ни один — 0 (вселенная не готова считать);
//! (2) Н-3 — два кошелька с разными монетами (№1 — только WBNB, №2 — только USDT): сигнал с базой USDT берёт первый
//!     свободный кошелёк, у которого есть база (core/cycle_pick_base.rs first_with_base: №1 — план «у кошелька нет
//!     USDT», дальше №2); базы нет ни у кого — причина «нет свободного кошелька с базой»; иной отказ плана — по виду
//!     (PlanErr::Other, П2-3) — сразу его причина.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{quote::cycle_held, node::abi}, arb::core::cycle_pick_base.

use std::collections::HashMap;
use std::str::FromStr;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, address};
use serde_json::Value;

use arb::core::cycle_pick_base::{PlanErr, first_with_base, no_base, none_with};
use arb::core::types::DexAccountId;
use arb::venues::bsc_dex::node::abi::IERC20;
use arb::venues::bsc_dex::quote::cycle_held::by_wallet;

const RAW_RPC: &str = "tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json";
const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");
const WBNB: Address = address!("0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c");

/// Записанные 32-байтные ответы balanceOf кошелька по USDT: (ненулевой, нулевой) — байты как от узла. Ошибок нет.
fn recorded() -> (Bytes, Bytes) {
    let rec: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(RAW_RPC).unwrap()).unwrap();
    let got: Vec<Bytes> = rec
        .iter()
        .filter(|e| e["method"] == "eth_call")
        .filter(|e| e["params"][0]["to"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(&format!("{USDT:#x}"))))
        .filter(|e| e["params"][0]["input"].as_str().is_some_and(|i| i.starts_with("0x70a08231")))
        .filter_map(|e| e["result"].as_str().filter(|r| r.len() == 66))
        .map(|r| Bytes::from_str(r).unwrap())
        .collect();
    let units = |b: &Bytes| IERC20::balanceOfCall::abi_decode_returns(b).unwrap();
    let full = got.iter().find(|b| !units(b).is_zero()).expect("ненулевой ответ").clone();
    let zero = got.iter().find(|b| units(b).is_zero()).expect("нулевой ответ").clone();
    (full, zero)
}

#[test]
fn failed_wallet_is_skipped_none_read_is_zero() {
    let (full, zero) = recorded();
    let bases = [USDT, WBNB];
    // Кошелёк №1: USDT 1 000, WBNB 0; №2: USDT — откат (пропуск только пары, П2-1), WBNB 1 000.
    let got = vec![Ok(full.clone()), Ok(zero.clone()), Err("откат".to_string()), Ok(full)];
    let (held, n, bad) = by_wallet(&bases, &got);
    assert_eq!(n, 2, "сбой пары пропустил весь кошелёк");
    assert!(held.contains(&USDT) && held.contains(&WBNB) && bad.is_empty());
    let (held, n, bad) = by_wallet(&bases, &[Err("откат".into()), Err("откат".into()), Ok(zero), Err("откат".into())]);
    assert!(n == 1 && held.is_empty() && bad == vec![WBNB], "база без ответа у всех — не названа: {bad:?}");
    let (held, n, _) = by_wallet(&bases, &[Err("откат".into()), Err("откат".into())]);
    assert!(n == 0 && held.is_empty(), "ни один не прочитан — не 0");
}

#[tokio::test]
async fn first_free_wallet_with_signal_base() {
    let (full, zero) = recorded();
    let units = |b: &Bytes| IERC20::balanceOfCall::abi_decode_returns(b).unwrap();
    let mut has: HashMap<(String, Address), U256> = HashMap::new();
    has.insert(("w1".to_string(), USDT), units(&zero));
    has.insert(("w1".to_string(), WBNB), units(&full));
    has.insert(("w2".to_string(), USDT), units(&full));
    has.insert(("w2".to_string(), WBNB), units(&zero));
    let list = ["w1".to_string(), "w2".to_string()];
    let pick = |base: Address, ticker: &'static str| {
        let has = has.clone();
        let list = list.clone();
        async move {
            let next = |tried: &[String]| list.iter().find(|w| !tried.contains(w)).map(|w| DexAccountId(w.clone()));
            let plan = |w: DexAccountId| {
                let units = has.get(&(w.0.clone(), base)).copied().unwrap_or_default();
                async move { if units.is_zero() { Err(PlanErr::NoBase(no_base(ticker))) } else { Ok(w.0) } }
            };
            first_with_base(DexAccountId("w1".into()), ticker, next, |_| true, plan).await
        }
    };
    assert_eq!(pick(USDT, "USDT").await, Ok("w2".to_string()), "сигнал USDT не у кошелька с USDT");
    assert_eq!(pick(WBNB, "WBNB").await, Ok("w1".to_string()), "сигнал WBNB не у первого кошелька с WBNB");
    let none = address!("0x7130d2a12b9bcbfae4f2634d864a1ee1ce3ead9c");
    assert_eq!(pick(none, "BTCB").await, Err(none_with("BTCB")), "базы нет ни у кого — причина не та");
    // Иной отказ плана (П2-3: по виду) — следующий кошелёк не пробуется, причина плана как есть.
    let other = first_with_base(DexAccountId("w1".into()), "USDT", |_: &[String]| Some(DexAccountId("w2".into())), |_| true, |_| async {
        Err::<String, _>(PlanErr::Other("порог dex_dex.min_profit_usd".into()))
    });
    assert_eq!(other.await, Err("порог dex_dex.min_profit_usd".to_string()));
}
