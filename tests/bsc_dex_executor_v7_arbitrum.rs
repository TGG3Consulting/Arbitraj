//! Файл: tests/bsc_dex_executor_v7_arbitrum.rs
//! Что проверяет: решение 585 ч. 8 п. 6 — приёмка исполнителя v7 и Universal Router на Arbitrum One по записям
//! tests/data/executor_v7_arbitrum_live_2026-12-23 (scripts/record_v7_chain_live.py) и v4_native_ur_arbitrum_2026-12-23,
//! блок 536071923. Без сети:
//! 1. запись о коде этой сборки: три SHA-256 README (фронт, движок, модуль); в каждой симуляции raw_rpc.json.gz код подменён
//!    ровно у трёх адресов — contracts/out/v7 байт в байт, блок — записи;
//! 2. v7 принимает только класс 19 (Uniswap V4) без крючка и 19 нативный без крючка, по 3 пула из 3. Закрыто: Balancer V3,
//!    V4 с крючком, классы Infinity, займ 42161 (развёртывание заёмщика и кредиторы) — своей записи нет;
//! 3. роутер принят только для вида uniswap_v4 и привязан к строке справочника uniswap-v4-arbitrum; dex.v4_native_exec и
//!    dex.executor_deploy_version = v7 справочник и советы для Arbitrum не задают — это решение владельца.
//!
//! Кто вызывает: cargo test. От чего зависит: exec/executor/{code, code_v7, live_proof, live_record}.rs,
//! exec/flash/{code, deploy_gate, records}.rs, pools/v4_native_ur.rs, config/first_run_dex.json, first_run.toml. Моков нет.

use std::io::Read;

use alloy_primitives::{Address, Bytes, hex};
use serde_json::Value;

use arb::venues::bsc_dex::exec::executor::code::Version;
use arb::venues::bsc_dex::exec::executor::live_rule::Hook;
use arb::venues::bsc_dex::exec::executor::{code_v7, deploy_gate, live_proof, live_record};
use arb::venues::bsc_dex::exec::flash;
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;
use arb::venues::bsc_dex::pools::v4_native_ur;

const DIR: &str = "tests/data/executor_v7_arbitrum_live_2026-12-23";
/// Блок записи 536071923 (README).
const HASH: &str = "0xadb586db9238c872ef4770017437d69e665d61da2e53f170738b633ba4fd0606";
const ARB: Option<u64> = Some(42161);

fn text(path: &str) -> String {
    std::fs::read_to_string(format!("{}/{path}", env!("CARGO_MANIFEST_DIR"))).expect(path)
}

fn json(path: &str) -> Value {
    serde_json::from_str(&text(path)).expect("JSON")
}

/// Журнал узла записи (gzip).
fn raw() -> Value {
    let path = format!("{}/{DIR}/raw_rpc.json.gz", env!("CARGO_MANIFEST_DIR"));
    let mut out = String::new();
    let file = std::fs::File::open(path).expect("raw_rpc.json.gz");
    flate2::read::GzDecoder::new(file)
        .read_to_string(&mut out)
        .expect("gzip");
    serde_json::from_str(&out).expect("JSON")
}

fn accepted(v: Version, chain: Option<u64>, k: ExecKind, hooks: Address) -> bool {
    live_proof::accepted_for(v, chain, k, false, hooks)
}

#[test]
fn record_is_about_this_v7_build() {
    let readme = text(&format!("{DIR}/README.md"));
    assert!(code_v7::bound(&readme), "README — о другой сборке");
    assert!(readme.contains(HASH));
    assert_eq!(
        live_record::chain_in(&readme, &text(&format!("{DIR}/summary.json"))),
        Ok(42161)
    );
    let want: Vec<Bytes> = code_v7::runtime_codes().expect("фронт, движок, модуль");
    assert_eq!(want.len(), 3);
    let raw = raw();
    let mut sims = 0;
    for r in raw
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["method"] == "eth_simulateV1")
    {
        assert_eq!(
            r["params"][1]["blockHash"], HASH,
            "симуляция не на блоке записи"
        );
        let ov = r["params"][0]["blockStateCalls"][0]["stateOverrides"]
            .as_object()
            .expect("подмены");
        let codes: Vec<Bytes> = ov
            .values()
            .filter_map(|v| v["code"].as_str())
            .map(|c| Bytes::from(hex::decode(c).unwrap()))
            .collect();
        assert_eq!(codes.len(), 3, "код подменён не у трёх адресов");
        assert!(
            want.iter().all(|w| codes.contains(w)),
            "в симуляции не сборка contracts/out/v7"
        );
        sims += 1;
    }
    assert_eq!(sims, 64);
}

#[test]
fn v7_accepts_only_plain_and_native_uniswap_v4() {
    let list = live_proof::verdicts_of(Version::V7, ARB);
    for x in list.as_ref().expect("запись разобрана") {
        let open = x.class.kind == 19 && matches!(x.class.hook, Hook::Without | Hook::Native);
        assert_eq!(x.accepted, open, "{:?}: {}", x.class, x.why);
        assert_eq!(
            (x.pools, x.proven),
            if open { (3, 3) } else { (0, 0) },
            "{:?}",
            x.class
        );
    }
    assert!(
        deploy_gate::refusal_for(Version::V7, ARB, list).is_none(),
        "развёртывание v7 открыто записью"
    );
    assert!(accepted(Version::V7, ARB, ExecKind::UniV4, Address::ZERO));
    // Закрыто: V4 с крючком и Balancer V3 (у v5 в этой сети принят — переход на v7 этот допуск снимает).
    assert!(
        !accepted(Version::V7, ARB, ExecKind::UniV4, Address::repeat_byte(1)),
        "V4 с крючком"
    );
    assert!(
        !accepted(Version::V7, ARB, ExecKind::BalancerV3, Address::ZERO),
        "Balancer V3"
    );
    assert!(accepted(
        Version::V5,
        ARB,
        ExecKind::BalancerV3,
        Address::ZERO
    ));
    // Чужая сеть этой записью не открывается.
    assert!(!accepted(
        Version::V7,
        Some(8453),
        ExecKind::UniV4,
        Address::ZERO
    ));
}

/// Займ 42161 открывает только своя запись flash_v1_arbitrum_* (exec/flash/records.rs), не приёмка исполнителя.
#[test]
fn flash_loan_stays_closed() {
    let texts = flash::records::texts();
    let sha = flash::code::runtime_sha256();
    for v in [Version::V5, Version::V6, Version::V7] {
        let why = flash::deploy_gate::refusal_for(&texts, ARB, sha, Some(v)).expect("займ закрыт");
        assert!(why.contains("записи нет"), "{why}");
    }
    assert!(
        flash::deploy_gate::embedded()
            .iter()
            .all(|s| s.chain_id != 42161)
    );
}

#[test]
fn router_is_bound_to_the_directory_row_and_switches_stay_unset() {
    let all: Vec<_> = v4_native_ur::accepted()
        .iter()
        .filter(|a| a.chain == 42161)
        .collect();
    let [a] = all[..] else {
        panic!("одна запись роутера Arbitrum")
    };
    assert_eq!(a.families, ["v4"], "Infinity этой записью не открыт");
    let book = json("config/first_run_dex.json");
    let rows: Vec<&Value> = book
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["chain_id"] == 42161)
        .collect();
    let row = rows
        .iter()
        .find(|r| r["id"] == "uniswap-v4-arbitrum")
        .expect("строка справочника");
    let of = |name: &str| {
        row["settings"][name]
            .as_str()
            .unwrap()
            .parse::<Address>()
            .unwrap()
    };
    assert_eq!(
        (a.router, a.permit2),
        (of("dex.universal_router"), of("dex.permit2"))
    );
    for r in &rows {
        for name in ["dex.v4_native_exec", "dex.executor_deploy_version"] {
            assert!(
                r["settings"][name].is_null() && r["venue_settings"][name].is_null(),
                "{} {name}",
                r["id"]
            );
        }
    }
    // Советы «Первого запуска»: у этих двух настроек нет строки для Arbitrum.
    let advice = text("config/first_run.toml");
    for part in advice.split("[[section").filter(|p| {
        p.contains("name = \"dex.v4_native_exec\"")
            || p.contains("name = \"dex.executor_deploy_version\"")
    }) {
        let area = part
            .lines()
            .find(|l| l.starts_with("area = "))
            .unwrap_or_default();
        assert!(!area.to_lowercase().contains("arb"), "{area}");
    }
}
