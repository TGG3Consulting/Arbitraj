//! Файл: tests/bsc_dex_executor_v6_arbitrum.rs
//! Что проверяет: приёмка исполнителя v6 на Arbitrum One по записи tests/data/executor_v6_arbitrum_live_2026-12-01 (решение 617:
//! блок 529228500 — до паузы хранилища Balancer V3; scripts/record_v7_chain_live.py --version v6). Без сети:
//! 1. запись о коде этой сборки: SHA-256 фронта и движка v6 в README; в каждой симуляции raw_rpc.json.gz код подменён у двух
//!    адресов — фронт и движок contracts/out/v6 байт в байт, блок — записи;
//! 2. вердикт правила (live_rule.rs): вид 19 Uniswap V4 без крючка — 3 пула из 3, 23 Balancer V3 — 2 из 2 (как у v5),
//!    остальные классы — нет.
//!
//! Кто вызывает: cargo test. От чего зависит: exec/executor/{code, live_proof, live_record, live_rule}.rs. Моков нет.

use std::io::Read;

use alloy_primitives::{Address, Bytes, hex};
use serde_json::Value;

use arb::venues::bsc_dex::exec::executor::code::{self, Version};
use arb::venues::bsc_dex::exec::executor::live_rule::{self, Hook};
use arb::venues::bsc_dex::exec::executor::{live_proof, live_record};
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;

const DIR: &str = "tests/data/executor_v6_arbitrum_live_2026-12-01";
/// Блок записи 529228500 (README).
const HASH: &str = "0x99443f8cc67ebd970c4c6d20769f0b1de0ea1130856ffb0c74856936d70a9b92";
const ARB: Option<u64> = Some(42161);

fn text(name: &str) -> String {
    std::fs::read_to_string(format!("{}/{DIR}/{name}", env!("CARGO_MANIFEST_DIR"))).expect(name)
}

/// Журнал узла записи (gzip).
fn raw() -> Value {
    let path = format!("{}/{DIR}/raw_rpc.json.gz", env!("CARGO_MANIFEST_DIR"));
    let mut out = String::new();
    let file = std::fs::File::open(path).expect("raw_rpc.json.gz");
    flate2::read::GzDecoder::new(file).read_to_string(&mut out).expect("gzip");
    serde_json::from_str(&out).expect("JSON")
}

fn accepted(v: Version, k: ExecKind) -> bool {
    live_proof::accepted_for(v, ARB, k, false, Address::ZERO)
}

#[test]
fn record_is_about_this_v6_build() {
    let readme = text("README.md");
    let front = code::runtime_sha256_of(Version::V6).expect("SHA-256 фронта v6");
    assert!(live_rule::bound(&readme, front), "README — о другом фронте");
    assert_eq!(live_record::chain_in(&readme, &text("summary.json")), Ok(42161));
    let want: [Bytes; 2] = [code::runtime_of(Version::V6).unwrap(), code::engine_v6().unwrap()];
    let raw = raw();
    let mut sims = 0;
    for r in raw.as_array().unwrap().iter().filter(|r| r["method"] == "eth_simulateV1") {
        assert_eq!(r["params"][1]["blockHash"], HASH, "симуляция не на блоке записи");
        let ov = r["params"][0]["blockStateCalls"][0]["stateOverrides"].as_object().expect("подмены");
        let codes: Vec<Bytes> = ov
            .values()
            .filter_map(|v| v["code"].as_str())
            .map(|c| Bytes::from(hex::decode(c).unwrap()))
            .collect();
        assert_eq!(codes.len(), 2, "код подменён не у двух адресов");
        assert!(want.iter().all(|w| codes.contains(w)), "в симуляции не сборка contracts/out/v6");
        sims += 1;
    }
    assert_eq!(sims, 61);
}

#[test]
fn v6_accepts_uniswap_v4_and_balancer_v3() {
    let v = live_proof::verdicts_of(Version::V6, ARB).as_ref().expect("запись разобрана");
    for x in v {
        let pools = match (x.class.kind, x.class.hook) {
            (19, Hook::Without) => 3,
            (23, Hook::Without) => 2,
            _ => 0,
        };
        assert_eq!((x.accepted, x.pools, x.proven), (pools > 0, pools, pools), "{:?}: {}", x.class, x.why);
    }
    assert!(accepted(Version::V6, ExecKind::UniV4));
    assert!(accepted(Version::V5, ExecKind::BalancerV3), "у v5 Balancer V3 на Arbitrum принят");
    assert!(accepted(Version::V6, ExecKind::BalancerV3), "у v6 — тоже (решение 617)");
    // Чужая сеть этой записью не открывается.
    assert!(!live_proof::accepted_for(Version::V6, Some(8453), ExecKind::UniV4, false, Address::ZERO));
}
