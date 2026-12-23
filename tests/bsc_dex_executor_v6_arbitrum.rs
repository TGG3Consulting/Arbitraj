//! Файл: tests/bsc_dex_executor_v6_arbitrum.rs
//! Что проверяет: приёмка исполнителя v6 на Arbitrum One по записи tests/data/executor_v6_live_2026-12-23 (публичный узел,
//! H = 536004137, tools/arbitrum_record/exec_v67_live.py; критика 23.12.2026, И1). Без сети:
//! 1. запись о коде этой сборки: SHA-256 фронта и движка v6 в README; в каждой симуляции raw_rpc.json.gz код подменён у двух
//!    адресов — фронт и движок contracts/out/v6 байт в байт, блок — H;
//! 2. вердикт правила (live_rule.rs): вид 19 Uniswap V4 без крючка принят (3 пула из 3), остальные классы — нет; Balancer V3
//!    (23) у v6 закрыт (пулы на паузе или пустые), у v5 в этой же сети принят — переход v5 → v6 снимает этот допуск.
//!
//! Кто вызывает: cargo test. От чего зависит: exec/executor/{code, live_proof, live_record, live_rule}.rs. Моков нет.

use std::io::Read;

use alloy_primitives::{Address, Bytes, hex};
use serde_json::Value;

use arb::venues::bsc_dex::exec::executor::code::{self, Version};
use arb::venues::bsc_dex::exec::executor::live_rule::{self, Hook};
use arb::venues::bsc_dex::exec::executor::{live_proof, live_record};
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;

const DIR: &str = "tests/data/executor_v6_live_2026-12-23";
/// Блок записи H = 536004137 (README).
const TAG: &str = "0x1ff2c629";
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
        assert_eq!(r["params"][1], TAG, "симуляция не на блоке H");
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
    assert!(sims > 0, "симуляций в записи нет");
}

#[test]
fn v6_accepts_only_plain_uniswap_v4() {
    let v = live_proof::verdicts_of(Version::V6, ARB).as_ref().expect("запись разобрана");
    for x in v {
        let plain_v4 = x.class.kind == 19 && x.class.hook == Hook::Without;
        assert_eq!(x.accepted, plain_v4, "{:?}: {}", x.class, x.why);
        assert_eq!((x.pools, x.proven), if plain_v4 { (3, 3) } else { (0, 0) }, "{:?}", x.class);
    }
    assert!(accepted(Version::V6, ExecKind::UniV4));
    assert!(accepted(Version::V5, ExecKind::BalancerV3), "у v5 Balancer V3 на Arbitrum принят");
    assert!(!accepted(Version::V6, ExecKind::BalancerV3), "у v6 записи Balancer V3 нет");
    // Чужая сеть этой записью не открывается.
    assert!(!live_proof::accepted_for(Version::V6, Some(8453), ExecKind::UniV4, false, Address::ZERO));
}
