//! Файл: tests/plugin_swap_fee_593.rs
//! Что делает: решение 593 — запись R-B (tests/data/algebra_plugin_fee_2026-12-23, README там же): у пулов Thirdfy обмен
//! берёт комиссию, которую ставит beforeSwap (квотер — до единицы), и она не зависит от отправителя и суммы; у
//! остальных видов fee() и проба совпадают — их чтение не менялось. Вид algebra_integral_base_plugin_v1_2 во всём,
//! кроме комиссии, равен algebra_integral_base_plugin_v1: те же поля семейства и те же места в коде.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::pools::{families, per_block}. Моков нет.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use alloy_primitives::U512;
use arb::venues::bsc_dex::pools::{families, per_block};
use serde_json::Value;

const OLD: &str = "algebra_integral_base_plugin_v1";
const NEW: &str = "algebra_integral_base_plugin_v1_2";
const DIVERGED: &str = "0xb1467649433e83a83d94982840d70e83a2847716";

fn rows(name: &str) -> Vec<(u64, Value)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/algebra_plugin_fee_2026-12-23").join(name);
    let v: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut out = Vec::new();
    for b in v["blocks"].as_array().unwrap() {
        for r in b["rows"].as_array().unwrap() {
            out.push((b["number"].as_u64().unwrap(), r.clone()));
        }
    }
    out
}

fn num(v: &Value) -> U512 {
    v.as_str().unwrap().parse().unwrap()
}

/// Комиссии пробы пула — по всем отправителям, суммам и сторонам, и число таких проб. Ответ без симуляции при
/// override = 0 или в одно слово (первый заход записи снимал её не у всех) не считается.
fn probed(row: &Value) -> (BTreeSet<u64>, usize) {
    let (mut out, mut count) = (BTreeSet::new(), 0);
    for b in row["before"].as_array().into_iter().flatten() {
        let fee = match b["override"].as_u64() {
            Some(0) => b["simulated"]["last_fee"].as_u64(),
            other => other,
        };
        if let Some(fee) = fee {
            out.insert(fee + b["plugin"].as_u64().unwrap());
            count += 1;
        }
    }
    (out, count)
}

/// Выход обмена внутри диапазона (SqrtPriceMath) при комиссии `fee`.
fn out(row: &Value, quote: &Value, fee: u64) -> U512 {
    let (price, liq) = (num(&row["globalState()"][0]), num(&row["liquidity()"][0]));
    let net = num(&quote["amount"]) * U512::from(1_000_000 - fee) / U512::from(1_000_000u32);
    let top = liq << 96usize;
    if quote["zto"].as_bool().unwrap() {
        let next = (top * price).div_ceil(top + net * price);
        (liq * (price - next)) >> 96usize
    } else {
        let next = price + (net << 96usize) / liq;
        top * (next - price) / next / price
    }
}

#[test]
fn thirdfy_swaps_at_the_probe_fee_on_every_block() {
    let mut blocks: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    let full = rows("base_simulated.json").into_iter().map(|r| (r, 12));
    for ((number, row), count) in full.chain(rows("base.json").into_iter().map(|r| (r, 2))) {
        if row["dex"] != "thirdfy" {
            continue;
        }
        let pool = row["pool"].as_str().unwrap().to_string();
        let (fees, seen) = probed(&row);
        // 3 отправителя × 2 суммы × 2 стороны.
        assert_eq!(seen, count, "{pool} {number}");
        let fees: Vec<u64> = fees.into_iter().collect();
        let [fee] = fees.as_slice() else {
            panic!("{pool} {number}: комиссия зависит от отправителя или суммы: {fees:?}");
        };
        let view: u64 = row["fee()"][0].as_str().unwrap().parse().unwrap();
        assert_eq!(view != *fee, pool == DIVERGED, "{pool} {number}");
        for q in row["quotes"].as_array().unwrap() {
            assert_eq!(out(&row, q, *fee), num(&q["out"]), "{pool} {number} {q}");
            assert!(pool != DIVERGED || out(&row, q, view) > num(&q["out"]));
        }
        blocks.entry(pool).or_default().insert(number);
    }
    assert_eq!(blocks.len(), 3);
    assert!(blocks[DIVERGED].len() >= 4, "{blocks:?}");
}

/// Прочие виды: fee() = проба у каждого пула и блока записи — их чтение остаётся прежним.
#[test]
fn other_families_read_the_same_fee_as_the_swap() {
    let mut pools: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in ["bsc.json", "base.json", "base_simulated.json", "base_treble_spot.json"] {
        for (number, row) in rows(file) {
            let (fees, seen) = probed(&row);
            if row["dex"] == "thirdfy" || seen == 0 {
                continue;
            }
            let view: u64 = row["fee()"][0].as_str().unwrap().parse().unwrap();
            assert_eq!(fees, BTreeSet::from([view]), "{file} {number} {}", row["pool"]);
            let dex = row["dex"].as_str().unwrap().to_string();
            pools.entry(dex).or_default().insert(row["pool"].as_str().unwrap().into());
        }
    }
    let got: Vec<(&str, usize)> = pools.iter().map(|(k, v)| (k.as_str(), v.len())).collect();
    let want = [("henjin", 2), ("hydrex-integral", 10), ("kim-v4-base", 1), ("quickswap-v4-base", 10),
        ("thena-v3", 10), ("treble-spot", 10), ("treble-v4", 6)];
    assert_eq!(got, want);
}

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push((path.display().to_string(), std::fs::read_to_string(&path).unwrap()));
        }
    }
}

/// Полный список мест: где код называет прежний вид, там же назван и новый; отличие одно — swap_probe.
#[test]
fn the_new_kind_stands_wherever_the_old_one_does() {
    let (a, b) = (families::make("t593", OLD).unwrap(), families::make("t593", NEW).unwrap());
    assert_eq!((a.kind, a.proto, a.graphable, a.tradable, a.fork), (b.kind, b.proto, b.graphable, b.tradable, b.fork));
    assert_eq!(a.executor_kind, b.executor_kind);
    assert_eq!((a.direct_module(), per_block::needs(a)), (b.direct_module(), per_block::needs(b)));
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let old_text = format!("\"{OLD}\"");
    let mut places = BTreeMap::new();
    for (path, text) in files.iter().filter(|(p, _)| !p.ends_with("_tests.rs")) {
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
        for (i, line) in lines.iter().enumerate() {
            let old = |l: &str| l.contains(&old_text) || [" ", "|", ",", ")"].iter().any(|end| l.contains(&format!("::BasePluginV1{end}")));
            if old(line) {
                // Новый вид — в той же или в следующей строке.
                let mut near = [Some(line), lines.get(i + 1)].into_iter().flatten();
                let new = near.any(|l| l.contains(&format!("\"{NEW}\"")) || l.contains("::BasePluginV12"));
                assert!(new, "{path}: {line}");
                *places.entry(path.rsplit('/').next().unwrap()).or_insert(0) += 1;
            }
        }
    }
    let want = BTreeMap::from([("base_plugin_v1.rs", 1), ("dex.rs", 1), ("exec_kind.rs", 1), ("families.rs", 1),
        ("family_variant.rs", 1), ("family_variant_of.rs", 1), ("first_run_dex.rs", 1)]);
    assert_eq!(places, want);
}
