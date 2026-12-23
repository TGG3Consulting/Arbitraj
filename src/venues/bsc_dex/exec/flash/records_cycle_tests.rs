//! Файл: venues/bsc_dex/exec/flash/records_cycle_tests.rs
//! Что делает: решение 579, этап 4 (суд 23.12) — записи tests/data/flash_v1_<сеть>_live_<дата>_cycle: займ → обмены через
//! настоящие пулы → возврат. По сырым ответам узла (raw_rpc.json), без моков, у каждого кредитора с пробой:
//! - принятый круг: шагов ≥ 2, пулы разные, каждый пул шага дал лог внутри вызова flash; подменены только коды заёмщика и
//!   исполнителя (codes_ok) — пулы не тронуты; покрытие записи = сумма перевода первым вызовом; чистая прибыль со знаком =
//!   прибыль CycleDone − покрытие;
//! - случаи-отказы (тот же круг, отдельные пробы): no_cover и covered откатились ровно тогда, когда чистая прибыль меньше
//!   требуемой; у убыточного круга причины — «repay» (FlashCycle.sol _run: без покрытия не хватает на возврат) и «profit»
//!   (flash: прирост базы меньше minProfit); тексты записи = ответам узла.
//!
//! Кто вызывает: cargo test (модуль подключён в exec/flash/mod.rs под cfg(test)).
//! От чего зависит: exec/flash/{records_tests, deploy_gate, abi}.rs, serde_json, tests/data записей.
//! Настройки: нет.

use alloy::sol_types::SolCall;
use alloy_primitives::{I256, U256};
use serde_json::Value;

use super::super::executor::code::Version;
use super::abi::FlashCycle;
use super::deploy_gate::Summary;
use super::records_tests::{codes_ok, file, on_disk};

/// Что делает: вызов № i пробы и ответ узла на него.
fn call(sim: &Value, i: usize) -> (&Value, &Value) {
    (&sim["params"][0]["blockStateCalls"][0]["calls"][i], &sim["response"]["result"][0]["calls"][i])
}

/// Что делает: (покрытие — сумма transfer первым вызовом, minProfit вызова flash) пробы. Ошибок нет (паника теста).
fn cover_and_need(sim: &Value) -> (U256, U256) {
    let bytes = |i: usize| alloy_primitives::hex::decode(call(sim, i).0["input"].as_str().unwrap()).unwrap();
    let flash = FlashCycle::flashCall::abi_decode(&bytes(1)).unwrap();
    (U256::from_be_slice(&bytes(0)[36..68]), flash.minProfit)
}

/// Что делает: целое со знаком из строки записи. Ошибок нет (паника теста).
fn num(v: &Value) -> I256 {
    v.as_str().unwrap().parse().unwrap()
}

/// Круг через два пула внутри займа и его отказы — у каждого кредитора каждой записи круга.
#[test]
fn cycle_records_swap_and_refuse() {
    let mut circles = 0;
    for r in &on_disk() {
        let sum: Value = serde_json::from_str(&r.text).unwrap();
        let steps: Vec<&str> = sum["steps"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
        if steps.is_empty() {
            continue;
        }
        let pools: std::collections::BTreeSet<String> =
            steps.iter().map(|s| s.split(':').nth(1).unwrap().to_ascii_lowercase()).collect();
        assert!(steps.len() >= 2 && pools.len() == steps.len(), "{}: пулы шагов повторяются", r.dir);
        let s: Summary = serde_json::from_str(&r.text).unwrap();
        let v = s.executor_version.as_deref().and_then(Version::parse).unwrap();
        let raw = file(&r.dir, "raw_rpc.json");
        let sims: Vec<&Value> = raw.as_array().unwrap().iter().filter(|e| e["method"] == "eth_simulateV1").collect();
        let cases: Vec<&Value> = sum["cases"].as_array().unwrap().iter().filter(|c| c.get("gas").is_some()).collect();
        assert_eq!(sims.len(), cases.len() * 3, "{}: на кредитора — круг и два отказа", r.dir);
        for (c, sims) in cases.iter().zip(sims.chunks(3)) {
            let who = format!("{}: {}", r.dir, c["lender"]);
            let done = c["cycle_done"] == true;
            let net = done.then(|| num(&c["net_profit"]));
            if let Some(net) = net {
                circles += 1;
                assert_eq!(num(&c["profit"]) - num(&c["cover"]), net, "{who}");
                assert_eq!(cover_and_need(sims[0]).0.to_string(), c["cover"], "{who}: покрытие");
                let logs = call(sims[0], 1).1["logs"].as_array().unwrap();
                for p in &pools {
                    let hit = logs.iter().any(|l| l["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(p)));
                    assert!(hit, "{who}: пул {p} не дал лога — обмена не было");
                }
                let last = logs.iter().rev().find_map(|l| l["data"].as_str().filter(|d| d.len() == 2 + 3 * 64));
                assert!(last.is_some_and(|d| U256::from_str_radix(&d[130..], 16).unwrap().to_string() == c["profit"]), "{who}");
            }
            for (x, sim) in c["refusals"].as_array().unwrap().iter().zip(&sims[1..]) {
                codes_ok(sim, v).unwrap_or_else(|e| panic!("{who}: {e}"));
                let (cover, need) = cover_and_need(sim);
                assert_eq!((cover.to_string(), need.to_string()), (x["cover"].as_str().unwrap().into(), x["min_profit"].as_str().unwrap().into()));
                let got = call(sim, 1).1;
                assert_eq!(x["reverted"] == true, got["status"] == "0x0", "{who}: {}", x["name"]);
                let Some(net) = net else { continue };
                let wanted = num(&x["min_profit"]) - num(&x["cover"]);
                assert!(wanted > I256::ZERO, "{who}: отказ проверяется при minProfit > 0");
                assert_eq!(x["reverted"] == true, net < wanted, "{who}: {}", x["name"]);
                if net < I256::ZERO {
                    let why = if x["name"] == "no_cover" { "execution reverted: repay" } else { "execution reverted: profit" };
                    assert_eq!(got["error"]["message"], why, "{who}");
                    assert!(x["why"].as_str().unwrap().contains(why), "{who}");
                }
            }
        }
    }
    assert!(circles > 0, "записей круга через пулы нет");
}
