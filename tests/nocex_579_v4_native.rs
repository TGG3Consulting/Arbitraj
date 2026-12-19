//! Файл: tests/nocex_579_v4_native.rs
//! Что проверяет: решение 579, этап 3 — пары с нативной валютой сети во вселенной (pools/universe_v4n.rs): на
//! ЗАПИСАННЫХ событиях Initialize PoolManager Uniswap V4 (tests/data/executor_v5_live_2026-11-21/raw_rpc.json, ответы
//! eth_getLogs узла; та же запись, что tests/bsc_dex_v4_native.rs) пул вселенной с currency0 = адрес 0 до предотбора
//! получает обёртку dex.native_wrapped (config/first_run_dex.json) на месте currency0 — адреса 0 в паре больше нет
//! (universe_state.rs его не отбросит), ключ записи вселенной и PoolId не меняются; пул без нативной — как был; без
//! обёртки и пара «нативная / обёртка» — как был (адрес 0 остаётся, пул не берётся, как раньше).
//! Суд по critique-impl3 Б1: проход всех пар (pools/universe_allpairs.rs) на монетах той же записи (валюты Initialize):
//! касса и хабы — первыми; за проход — не больше бюджета блоков, место продолжает круг и обнуляется в конце — хвост
//! событий создания (после волны 3) не ждёт конца пар.
//! От чего зависит: pools/{universe_allpairs, universe_v4n, universe_store, abi_v4, families}.rs.

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::Address;
use serde_json::Value;

use arb::venues::bsc_dex::pools::abi_v4::IUniswapV4;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::universe_allpairs;
use arb::venues::bsc_dex::pools::universe_store::UniPool;
use arb::venues::bsc_dex::pools::universe_v4n;

/// Все логи Initialize Uniswap V4 из записи (ответы eth_getLogs).
fn initialize_logs() -> Vec<Log> {
    let raw = std::fs::read_to_string("tests/data/executor_v5_live_2026-11-21/raw_rpc.json").unwrap();
    let calls: Vec<Value> = serde_json::from_str(&raw).unwrap();
    calls
        .iter()
        .filter(|c| c["method"] == "eth_getLogs")
        .filter_map(|c| c["result"].as_array())
        .flatten()
        .filter_map(|l| serde_json::from_value::<Log>(l.clone()).ok())
        .filter(|l| l.topics().first() == Some(&IUniswapV4::Initialize::SIGNATURE_HASH))
        .collect()
}

/// Обёртка нативной монеты из справочника первого запуска.
fn wrapped() -> Address {
    let raw = std::fs::read_to_string("config/first_run_dex.json").unwrap();
    let at = raw.find("\"dex.native_wrapped\"").unwrap();
    let tail = &raw[at + "\"dex.native_wrapped\"".len()..];
    let start = tail.find("\"0x").unwrap() + 1;
    tail[start..start + 42].parse().unwrap()
}

#[test]
fn universe_native_v4_pair_takes_wrapped() {
    let f = families::make("uniswap-v4-t-uni-native", "uniswap_v4").unwrap();
    let w = wrapped();
    let (mut native, mut plain) = (0, 0);
    for log in initialize_logs() {
        let e = IUniswapV4::Initialize::decode_log_data(&log.inner.data).unwrap();
        let p = UniPool {
            family: f.id.to_string(),
            address: log.inner.address,
            token0: e.currency0,
            token1: e.currency1,
            source: "tail".into(),
            block: log.block_number.unwrap_or_default(),
            live: true,
            id: Some(e.id),
            multi: false,
            cand: None,
        };
        let got = universe_v4n::pair(f, Some(w), p.clone());
        assert_eq!((got.key(), got.id, got.address), (p.key(), p.id, p.address), "ключ вселенной и PoolId те же");
        if e.currency0.is_zero() {
            native += 1;
            assert_eq!((got.token0, got.token1), (w, e.currency1), "нативная → обёртка на месте currency0");
            assert!(universe_v4n::pair(f, None, p.clone()).token0.is_zero(), "без обёртки — как было");
            let mut same = p.clone();
            same.token1 = w;
            assert!(universe_v4n::pair(f, Some(w), same).token0.is_zero(), "нативная / обёртка — как было");
        } else {
            plain += 1;
            assert_eq!(got, p, "пул без нативной не меняется");
        }
    }
    assert!(native > 0 && plain > 0, "в записи есть пулы с нативной currency0 и без неё");
}

#[test]
fn all_pairs_pass_is_bounded_and_resumes() {
    let w = wrapped();
    let mut coins: Vec<Address> = Vec::new();
    for log in initialize_logs() {
        let e = IUniswapV4::Initialize::decode_log_data(&log.inner.data).unwrap();
        coins.extend([e.currency0, e.currency1].into_iter().filter(|a| !a.is_zero()));
    }
    let all = universe_allpairs::order(&coins, &[w]);
    assert_eq!(all[0], w, "хаб (обёртка) — первым");
    let parts = all.len().div_ceil(2);
    assert!(parts >= 3, "монет записи хватает на несколько кусков: {}", all.len());
    let circle = universe_allpairs::blocks(parts, 0, 0).2;
    let (budget, mut at, mut seen) = ((circle / 7).max(2), 0u64, Vec::new());
    for pass in 0..=circle.div_ceil(budget) {
        let (todo, next, total) = universe_allpairs::blocks(parts, at, budget);
        assert!(todo.len() as u64 <= budget, "проход {pass}: блоков больше бюджета — хвост ждал бы");
        if pass == 0 {
            assert!(todo.iter().take(parts).all(|b| b.0 == 0), "первые блоки — с куском хабов и кассы");
        }
        seen.extend(todo);
        at = next;
        if at == 0 {
            assert_eq!(seen.len() as u64, total, "круг пройден целиком, без повторов");
            return;
        }
    }
    panic!("круг не замкнулся");
}
