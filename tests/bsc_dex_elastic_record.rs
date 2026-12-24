//! Файл: tests/bsc_dex_elastic_record.rs
//! Что проверяет: П2 (решение 81) — расчёт KyberSwap Elastic v2 бота (math/swap_elastic.rs) равен ответу QuoterV2 на записи
//! публичного узла BSC tests/data/elastic_<дата>/responses.json.gz (tools/public_record/bsc_families.py elastic).
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::{math, node, pools}. Моков нет.

use std::collections::BTreeMap;

use alloy::sol_types::SolCall;
use alloy_primitives::U256;
use serde_json::Value;

use arb::venues::bsc_dex::math::swap_elastic::{self, ElasticState};
use arb::venues::bsc_dex::node::abi_dex::IElasticQuoterV2;
use arb::venues::bsc_dex::pools::abi_elastic::IElasticPool;
use arb::venues::bsc_dex::pools::ticks::{TickData, TickMap};

/// Ответ {"ok": "0x…"} записи → значение вызова ABI бота; None — откат.
fn ret<C: SolCall>(v: &Value) -> Option<C::Return> {
    let b = alloy_primitives::hex::decode(v["ok"].as_str()?).expect("hex");
    Some(C::abi_decode_returns(&b).expect("ABI бота"))
}

/// Расчёт Elastic v2 (math/swap_elastic) = QuoterV2.quoteExactInputSingle того же блока на записи публичного узла BSC
/// (tools/public_record/bsc_families.py elastic): состояние и тики — ABI бота (abi_elastic, load_elastic parse_ticks). Вход
/// больше, чем у пула есть на выход, квотер откатывает (перевод из пула) — такие строки не сверяются.
#[test]
fn elastic_quote_matches_quoter() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("elastic_")))
        .collect();
    dirs.sort();
    let file = std::fs::File::open(dirs.pop().expect("запись").join("responses.json.gz")).unwrap();
    let rec: Value = serde_json::from_reader(flate2::read::GzDecoder::new(file)).unwrap();
    let mut checked = 0;
    for p in rec["pools"].as_array().unwrap() {
        let st = ret::<IElasticPool::getPoolStateCall>(&p["getPoolState"]).unwrap();
        let liq = ret::<IElasticPool::getLiquidityStateCall>(&p["getLiquidityState"]).unwrap();
        let mut map = BTreeMap::new();
        for (t, raw) in p["ticks"].as_object().unwrap() {
            let i = ret::<IElasticPool::ticksCall>(raw).unwrap();
            if i.liquidityGross > 0 {
                map.insert(t.parse::<i32>().unwrap(), TickData { gross: i.liquidityGross, net: i.liquidityNet });
            }
        }
        let spacing = ret::<IElasticPool::tickDistanceCall>(&p["tickDistance"]).unwrap().as_i32();
        let ticks = TickMap { spacing, ticks: map.into(), words: (i16::MIN, i16::MAX) };
        let state = ElasticState {
            sqrt_p: U256::from(st.sqrtP),
            current_tick: st.currentTick.as_i32(),
            base_l: liq.baseL,
            reinvest_l: liq.reinvestL,
            fee_units: ret::<IElasticPool::swapFeeUnitsCall>(&p["swapFeeUnits"]).unwrap().to(),
            ticks: &ticks,
            v1: false,
        };
        let token0 = p["token0"]["ok"].as_str().unwrap()[26..].to_lowercase();
        for q in p["quotes"].as_array().unwrap() {
            let Some(want) = ret::<IElasticQuoterV2::quoteExactInputSingleCall>(q) else { continue };
            let zero = q["tokenIn"].as_str().unwrap().to_lowercase().ends_with(&token0);
            let amount: U256 = q["amountIn"].as_str().unwrap().parse().unwrap();
            let ours = swap_elastic::swap(&state, zero, true, amount).unwrap();
            assert_eq!((ours.amount_in, ours.amount_out), (want.usedAmount, want.returnedAmount), "{} {amount}", p["pool"]);
            checked += 1;
        }
    }
    assert!(checked > 0, "ни одного ответа квотера");
}
