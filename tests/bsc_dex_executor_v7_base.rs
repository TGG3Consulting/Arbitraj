//! Файл: tests/bsc_dex_executor_v7_base.rs
//! Что проверяет: решение 584 — приёмка исполнителя v7 и Universal Router 2.1.2 на Base по записям
//! tests/data/executor_v7_base_live_2026-12-23 (scripts/record_v7_chain_live.py) и v4_native_ur_base_2026-12-23, блок 74397209.
//! Без сети, по образцу tests/bsc_dex_executor_v7_arbitrum.rs:
//! 1. запись о коде этой сборки: три SHA-256 README; в каждой симуляции raw_rpc.json.gz код подменён ровно у трёх адресов —
//!    contracts/out/v7 байт в байт, блок — записи;
//! 2. v7 принимает только класс 19 (Uniswap V4) без крючка и 19 нативный, по 3 пула из 3. Закрыто: Balancer V3, V4 с крючком,
//!    классы Infinity;
//! 3. роутер принят только для вида uniswap_v4 и привязан к строке справочника uniswap-v4-base; dex.v4_native_exec и
//!    dex.executor_deploy_version справочник и советы для Base не задают — это решение владельца.
//!
//! Кто вызывает: cargo test. От чего зависит: exec/executor/{code_v7, live_proof, live_record, deploy_gate}.rs,
//! pools/v4_native_ur.rs, config/first_run_dex.json, first_run.toml. Моков нет.

use std::io::Read;

use alloy_primitives::{Address, Bytes, hex};
use serde_json::Value;

use arb::venues::bsc_dex::exec::executor::code::Version;
use arb::venues::bsc_dex::exec::executor::live_rule::Hook;
use arb::venues::bsc_dex::exec::executor::{code_v7, deploy_gate, live_proof, live_record};
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;
use arb::venues::bsc_dex::pools::v4_native_ur;

const DIR: &str = "tests/data/executor_v7_base_live_2026-12-23";
/// Блок обеих записей 74397209 (README).
const HASH: &str = "0x638a913cbd46f224531fc2c69afc402a8577c1730fa71d57098c51fd4e32909a";
const BASE: Option<u64> = Some(8453);

fn text(path: &str) -> String {
    std::fs::read_to_string(path).expect(path)
}

/// Журнал узла записи (gzip).
fn raw() -> Vec<Value> {
    let file = std::fs::File::open(format!("{DIR}/raw_rpc.json.gz")).expect("raw_rpc.json.gz");
    let mut out = String::new();
    flate2::read::GzDecoder::new(file).read_to_string(&mut out).expect("gzip");
    serde_json::from_str(&out).expect("JSON")
}

#[test]
fn record_is_about_this_v7_build() {
    let readme = text(&format!("{DIR}/README.md"));
    assert!(code_v7::bound(&readme), "README — о другой сборке");
    assert!(readme.contains(HASH));
    assert!(text("tests/data/v4_native_ur_base_2026-12-23/README.md").contains(HASH));
    let summary = text(&format!("{DIR}/summary.json"));
    assert_eq!(live_record::chain_in(&readme, &summary), Ok(8453));
    let want: Vec<Bytes> = code_v7::runtime_codes().expect("фронт, движок, модуль");
    let mut sims = 0;
    for r in raw().iter().filter(|r| r["method"] == "eth_simulateV1") {
        assert_eq!(r["params"][1]["blockHash"], HASH, "не блок записи");
        let state = &r["params"][0]["blockStateCalls"][0]["stateOverrides"];
        let codes: Vec<Bytes> = state
            .as_object()
            .expect("подмены")
            .values()
            .filter_map(|v| v["code"].as_str())
            .map(|c| Bytes::from(hex::decode(c).unwrap()))
            .collect();
        assert_eq!((codes.len(), want.len()), (3, 3), "код подменён не у трёх адресов");
        assert!(want.iter().all(|w| codes.contains(w)), "в симуляции не сборка contracts/out/v7");
        sims += 1;
    }
    assert_eq!(sims, 58);
}

#[test]
fn v7_accepts_only_plain_and_native_uniswap_v4() {
    let list = live_proof::verdicts_of(Version::V7, BASE);
    for x in list.as_ref().expect("запись разобрана") {
        let open = x.class.kind == 19 && matches!(x.class.hook, Hook::Without | Hook::Native);
        assert_eq!(x.accepted, open, "{:?}: {}", x.class, x.why);
        assert_eq!((x.pools, x.proven), if open { (3, 3) } else { (0, 0) }, "{:?}", x.class);
    }
    assert!(deploy_gate::refusal_for(Version::V7, BASE, list).is_none(), "развёртывание v7 открыто записью");
    let accepted = |v, k, hooks| live_proof::accepted_for(v, BASE, k, false, hooks);
    assert!(accepted(Version::V7, ExecKind::UniV4, Address::ZERO));
    assert!(!accepted(Version::V7, ExecKind::UniV4, Address::repeat_byte(1)), "V4 с крючком");
    // Balancer V3 на блоке записи — на паузе; у v5 в этой сети принят — переход на v7 этот допуск снимает.
    assert!(!accepted(Version::V7, ExecKind::BalancerV3, Address::ZERO), "Balancer V3");
    assert!(accepted(Version::V5, ExecKind::BalancerV3, Address::ZERO));
}

#[test]
fn router_is_bound_to_the_directory_row_and_switches_stay_unset() {
    let all: Vec<_> = v4_native_ur::accepted().iter().filter(|a| a.chain == 8453).collect();
    let [a] = all[..] else {
        panic!("одна запись роутера Base")
    };
    assert_eq!(a.families, ["v4"], "Infinity этой записью не открыт");
    let book: Vec<Value> = serde_json::from_str(&text("config/first_run_dex.json")).expect("JSON");
    let rows: Vec<&Value> = book.iter().filter(|r| r["chain_id"] == 8453).collect();
    let row = rows.iter().find(|r| r["id"] == "uniswap-v4-base").expect("строка справочника");
    let of = |name: &str| row["settings"][name].as_str().unwrap().parse::<Address>().unwrap();
    assert_eq!((a.router, a.permit2), (of("dex.universal_router"), of("dex.permit2")));
    assert_eq!(row["settings"]["dex.universal_router_version"], "2.1.2");
    let switches = ["dex.v4_native_exec", "dex.executor_deploy_version"];
    for r in &rows {
        for name in switches {
            assert!(r["settings"][name].is_null() && r["venue_settings"][name].is_null(), "{} {name}", r["id"]);
        }
    }
    // Советы «Первого запуска»: у этих двух настроек нет строки для Base.
    let advice = text("config/first_run.toml");
    for part in advice.split("[[section").filter(|p| switches.iter().any(|n| p.contains(&format!("name = \"{n}\"")))) {
        let area = part.lines().find(|l| l.starts_with("area = ")).unwrap_or_default();
        assert!(!area.to_lowercase().contains("base"), "{area}");
    }
}
