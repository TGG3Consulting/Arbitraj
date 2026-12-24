//! Файл: tests/bsc_dex_executor_v7_base.rs
//! Что проверяет: решения 584, 617 — приёмка исполнителя v7 на Base по записи tests/data/executor_v7_base_live_2026-12-01 (блок
//! 64795000, до паузы хранилища Balancer V3) и роутеров v4_native_ur_base_2026-12-23, v4_native_ur_base_infinity_2026-12-24.
//! Без сети, по образцу tests/bsc_dex_executor_v7_arbitrum.rs:
//! 1. запись о коде этой сборки: три SHA-256 README; в каждой симуляции raw_rpc.json.gz код подменён ровно у трёх адресов —
//!    contracts/out/v7 байт в байт, блок — записи;
//! 2. v7 принимает 19, 20, 21, 23 без крючка и нативные 19, 20, 21; с крючком — ничего. Ни один класс прежней записи
//!    (executor_v7_base_live_2026-12-23) не закрылся;
//! 3. роутеры — uniswap_v4 и Infinity CL (Bin закрыт) — привязаны к строкам справочника; dex.v4_native_exec и
//!    dex.executor_deploy_version справочник и советы для Base не задают — это решение владельца.
//!
//! Кто вызывает: cargo test. От чего зависит: exec/executor/{code_v7, live_proof, live_record, deploy_gate}.rs,
//! pools/v4_native_ur.rs, config/first_run_dex.json, first_run.toml. Моков нет.

use std::io::Read;

use alloy_primitives::{Address, Bytes, hex};
use serde_json::Value;

use arb::venues::bsc_dex::exec::executor::code::{self, Version};
use arb::venues::bsc_dex::exec::executor::live_rule::{self, Hook};
use arb::venues::bsc_dex::exec::executor::{code_v7, deploy_gate, live_proof, live_record};
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;
use arb::venues::bsc_dex::pools::v4_native_ur;

const DIR: &str = "tests/data/executor_v7_base_live_2026-12-01";
/// Блок записи 64795000 (README).
const HASH: &str = "0xb0b1b9ef7e4af02374f3c0b1f659fba93b0f3ad90883db1293446ea7d3fed8a3";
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
    assert_eq!(sims, 139);
}

#[test]
fn v7_accepts_every_class_the_record_proves() {
    use Hook::{Native, Without};
    let want = [((19, Without), 3), ((20, Without), 3), ((21, Without), 3), ((23, Without), 4), ((19, Native), 3), ((20, Native), 3), ((21, Native), 2)];
    let list = live_proof::verdicts_of(Version::V7, BASE);
    for x in list.as_ref().expect("запись разобрана") {
        let pools = want.iter().find(|(c, _)| *c == (x.class.kind, x.class.hook)).map_or(0, |(_, n)| *n);
        assert_eq!((x.accepted, x.pools, x.proven), (pools > 0, pools, pools), "{:?}: {}", x.class, x.why);
    }
    assert!(deploy_gate::refusal_for(Version::V7, BASE, list).is_none(), "развёртывание v7 открыто записью");
    // «Было — стало»: каждый класс, открытый прежней записью 23.12, открыт и новой.
    let old = |f: &str| text(&format!("tests/data/executor_v7_base_live_2026-12-23/{f}"));
    let sha = code::runtime_sha256_of(Version::V7);
    let was = live_rule::judge(&old("README.md"), &old("summary.json"), &old("hooks_reject.json"), sha).expect("прежняя запись");
    let was: Vec<_> = was.iter().filter(|x| x.accepted).map(|x| x.class).collect();
    assert_eq!(was.len(), 2);
    assert!(list.as_ref().unwrap().iter().filter(|x| was.contains(&x.class)).all(|x| x.accepted));
    let accepted = |v, k, hooks| live_proof::accepted_for(v, BASE, k, false, hooks);
    assert!(!accepted(Version::V7, ExecKind::UniV4, Address::repeat_byte(1)), "V4 с крючком");
    assert!(accepted(Version::V7, ExecKind::BalancerV3, Address::ZERO));
    assert!(accepted(Version::V5, ExecKind::BalancerV3, Address::ZERO));
}

#[test]
fn router_is_bound_to_the_directory_row_and_switches_stay_unset() {
    let all: Vec<_> = v4_native_ur::accepted().iter().filter(|a| a.chain == 8453).collect();
    let [a, inf] = all[..] else {
        panic!("две записи роутеров Base")
    };
    assert_eq!(a.families, ["v4"]);
    assert_eq!(inf.families, ["infinity_cl"], "Bin закрыт: ни один пул Bin на Base не вмещает вход 0,1 ETH");
    let book: Vec<Value> = serde_json::from_str(&text("config/first_run_dex.json")).expect("JSON");
    let rows: Vec<&Value> = book.iter().filter(|r| r["chain_id"] == 8453).collect();
    let row = rows.iter().find(|r| r["id"] == "uniswap-v4-base").expect("строка справочника");
    let of = |name: &str| row["settings"][name].as_str().unwrap().parse::<Address>().unwrap();
    assert_eq!((a.router, a.permit2), (of("dex.universal_router"), of("dex.permit2")));
    let row_inf = rows.iter().find(|r| r["id"] == "pancakeswap-infinity-clmm-base").expect("строка справочника Infinity");
    let of_inf = |name: &str| row_inf["settings"][name].as_str().unwrap().parse::<Address>().unwrap();
    assert_eq!((inf.router, inf.permit2), (of_inf("dex.universal_router"), of_inf("dex.permit2")));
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
