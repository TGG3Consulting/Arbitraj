//! Файл: tests/executor_v5_base_live/mod.rs
//! Что делает: T488-02 (решения 400, 461, 488) — запись приёмки исполнителя v5 своим узлом Base
//! (tests/data/executor_v5_base_live_2026-11-29, scripts/record_v5_chain_live.py, eth_simulateV1 на H = 63809354, только
//! чтение) подключена к боту строкой SOURCES (exec/executor/live_record.rs) вместо executor_v5_base_2026-11-26. Без сети:
//! 1. Сторож: README несёт SHA-256 кода v5 и «- chainId: 8453» = chain_id строк summary.json = eth_chainId узла; в каждой
//!    симуляции код подменён только у X и побайтно = bin-runtime v5, блок — H (assert_record родителя).
//! 2. Вердикт правила live_rule.rs для (v5, 8453): приняты 19 Uniswap V4 без крючка (3 из 3) и 23 Balancer V3 (4 из 4:
//!    3 пула без крючка и 1 StableSurge — шаг BALANCER_V3 бот судит одним классом «без крючка», entry.rs shape);
//!    виды крючка static / mev — строки «нет пулов» (класс 23 от них не зависит: пулы класса есть); 19 с крючком, 20, 21 —
//!    не приняты. find берёт эту запись (одна запись на пару «версия, сеть»).
//!
//! Кто вызывает: tests/bsc_dex_executor_v5_live.rs (mod).
//! От чего зависит: функции и импорты родителя (assert_record, json, class, v5, live_proof, deploy_gate).

use alloy_primitives::Address;

use super::{
    ExecKind, Hook, Version, assert_record, class, deploy_gate, json, live_proof, live_record, v5,
};

const DIR: &str = "tests/data/executor_v5_base_live_2026-11-29";
/// Блок H = 63809354 (README записи).
const TAG: &str = "0x3cda74a";
/// Пустой адрес X, на котором исполнен подменённый v5 (README записи).
const X: &str = "0x9daedbf6284426947731167c6123dcd059ecbd1a";
const BASE: Option<u64> = Some(8453);

#[test]
fn base_record_bound_to_v5_code_and_node() {
    assert_record(DIR, 8453, TAG, X);
    let rows = json(DIR, "summary.json");
    let rows = rows.as_array().unwrap();
    let (mut calls, mut empty) = (0, Vec::new());
    for r in rows {
        assert_eq!(r["chain_id"], 8453);
        match r["case"].as_str().unwrap() {
            "нет пулов" => {
                assert_eq!(r["kind"], 23);
                empty.push(r["bv3_hook_kind"].as_str().unwrap().to_string());
            }
            "a" | "b" => {
                assert_eq!(r["status"], 1, "{r}");
                assert_eq!(r["x_left"]["usdt"], "0");
                assert_eq!(r["x_left"]["coin"], "0");
                assert_eq!(r["got_eq_swap_credit"], true);
                let q = if r["case"] == "a" {
                    "quoter_out"
                } else {
                    "quoter_out_after_a"
                };
                assert_eq!(r["got"], r[q], "{r}");
                calls += 1;
            }
            case => panic!("неожиданный вызов {case}"),
        }
    }
    // 3 пула V4 + 4 пула Balancer V3, по (а) и (б).
    assert_eq!(calls, 14);
    assert_eq!(empty, ["static", "mev"]);
    assert_eq!(json(DIR, "hooks_reject.json").as_array().unwrap().len(), 0);
}

#[test]
fn base_v5_accepts_v4_and_balancer_v3() {
    assert_eq!(live_proof::record_of(Version::V5, BASE), Some(DIR));
    let found = live_record::find(Version::V5, BASE).expect("запись пары (v5, 8453)");
    assert_eq!(found.dir, DIR);
    let v = live_proof::verdicts_of(Version::V5, BASE).as_ref().unwrap();
    for x in v {
        let want = if x.class == class(19, Hook::Without) {
            (3, 3, true)
        } else if x.class == class(23, Hook::Without) {
            (4, 4, true)
        } else {
            (0, 0, false)
        };
        assert_eq!((x.pools, x.proven, x.accepted), want, "{}", x.why);
    }
    let w23 = &v
        .iter()
        .find(|x| x.class == class(23, Hook::Without))
        .unwrap()
        .why;
    assert!(w23.starts_with("принят: доказано 4 из 4 пулов"), "{w23}");
    assert!(v5(BASE, ExecKind::UniV4));
    assert!(v5(BASE, ExecKind::BalancerV3));
    let hook = Address::repeat_byte(0x11);
    assert!(live_proof::admits_for(Version::V5, BASE, ExecKind::UniV4, false, hook).is_err());
    assert!(deploy_gate::refusal_at(BASE).is_none());
    let list = live_proof::listing_for(Version::V5, BASE);
    assert!(list.contains(DIR), "{list}");
}
