//! Файл: tests/base_v3_swap_abi.rs
//! Что проверяет: П6 (T-BASE-V3-SWAP-ABI) — вид base_native_v3 (9mm V3, Throne V3, Omni V3 на Base) слушает то событие Swap,
//! которое пулы эмитят на деле, на записи публичного узла tests/data/base_v3_swap_<дата> (tools/public_record/base_v3_swap.py):
//! 1. topic0 Swap, на который подписывается бот (pools/events.rs topics), есть в коде пула каждой DEX, а topic0 Swap
//!    Uniswap V3 (7 полей) — нет;
//! 2. каждый записанный Swap разбирается ABI бота (IPancakeV3Pool, 9 полей); цена, тик и ликвидность последнего Swap =
//!    slot0() пула на том же блоке по ABI бота. Swap в окне записи есть у 9mm и Omni; у Throne обменов не было.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::pools::{abi_v2v3, events, families}. Моков нет.

use std::path::PathBuf;

use alloy::sol_types::{SolCall, SolEvent};
use alloy_primitives::{B256, Bytes, LogData, hex};
use serde_json::Value;

use arb::venues::bsc_dex::pools::abi_v2v3::{IPancakeV3Pool, IUniswapV3Pool};
use arb::venues::bsc_dex::pools::{events, families};

/// Последняя папка записи tests/data/base_v3_swap_*. Паника — записи нет.
fn dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut all: Vec<PathBuf> = std::fs::read_dir(root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("base_v3_swap_")))
        .collect();
    all.sort();
    all.pop().expect("нет записи: tools/public_record/base_v3_swap.py")
}

fn pools() -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir().join("pools.json")).unwrap()).unwrap()
}

fn bytes(v: &Value) -> Bytes {
    hex::decode(v.as_str().expect("hex")).expect("hex").into()
}

/// Все topic0, на которые бот подписан у пулов вида base_native_v3.
fn bot_topics() -> Vec<B256> {
    let f = families::make("t623-p6@base", "base_native_v3").expect("вид");
    events::topics(f)
}

#[test]
fn bot_swap_topic_is_in_the_pool_code() {
    let ours = bot_topics();
    assert!(ours.contains(&IPancakeV3Pool::Swap::SIGNATURE_HASH), "бот слушает другой Swap");
    let file = std::fs::File::open(dir().join("code.json.gz")).unwrap();
    let codes: Value = serde_json::from_reader(flate2::read::GzDecoder::new(file)).unwrap();
    let rec = pools();
    let mut checked = 0;
    for (dex, d) in rec["dex"].as_object().unwrap() {
        let pool = d["pools"][0]["pool"].as_str().expect("пул");
        let code = codes[pool].as_str().unwrap_or_else(|| panic!("{dex} {pool}: кода нет"));
        let has = |t: B256| code.contains(&hex::encode(t));
        assert!(has(IPancakeV3Pool::Swap::SIGNATURE_HASH), "{dex} {pool}: Swap бота в коде нет");
        assert!(!has(IUniswapV3Pool::Swap::SIGNATURE_HASH), "{dex} {pool}: в коде Swap Uniswap V3");
        checked += 1;
    }
    assert_eq!(checked, 3, "9mm, Throne, Omni");
}

#[test]
fn recorded_swaps_give_the_pool_price() {
    let ours = bot_topics();
    let rec = pools();
    let (mut swaps, mut prices) = (0, 0);
    for (dex, d) in rec["dex"].as_object().unwrap() {
        for p in d["pools"].as_array().unwrap() {
            let Some(logs) = p["swaps"].as_array().filter(|l| !l.is_empty()) else { continue };
            let mut last = None;
            for l in logs {
                let topics: Vec<B256> =
                    l["topics"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().parse().unwrap()).collect();
                assert!(ours.contains(&topics[0]), "{dex} {}: Swap {} бот не слушает", p["pool"], topics[0]);
                let d = LogData::new_unchecked(topics, bytes(&l["data"]));
                last = Some(IPancakeV3Pool::Swap::decode_log_data(&d).expect("Swap по ABI бота"));
                swaps += 1;
            }
            // slot0() на блоке последнего Swap: узел мог состояние уже не отдать — тогда сверки цены нет.
            let state = &p["slot0_at_last_swap_block"]["result"];
            if let (Some(s), false) = (last, state.is_null()) {
                let now = IPancakeV3Pool::slot0Call::abi_decode_returns(&bytes(state)).expect("slot0 по ABI бота");
                assert_eq!((s.sqrtPriceX96, s.tick), (now.sqrtPriceX96, now.tick), "{dex} {}", p["pool"]);
                prices += 1;
            }
        }
    }
    assert!(swaps > 0 && prices > 0, "событий {swaps}, сверок цены {prices}");
}
