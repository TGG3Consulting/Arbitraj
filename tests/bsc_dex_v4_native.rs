//! Файл: tests/bsc_dex_v4_native.rs
//! Что проверяет: нативная валюта (currency0 = адрес 0) в пулах обычного Uniswap V4 (pools/v4_native.rs) — на
//! записанных событиях Initialize PoolManager (tests/data/executor_v5_live_2026-11-21/raw_rpc.json, eth_getLogs узла):
//! PoolId ключа из события совпадает с topics[1]; пул с нативной currency0 получает в паре обёртку
//! dex.native_wrapped (значение — config/first_run_dex.json) на месте currency0 (порядок ключа), ключ не меняется;
//! без обёртки и для пары «нативная / обёртка» — причина отказа; пул без нативной не меняется.
//! От чего зависит: pools/{v4_native, discover_v4, abi_v4, key, families}.rs.

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::Address;
use serde_json::Value;

use arb::venues::bsc_dex::pools::abi_v4::IUniswapV4;
use arb::venues::bsc_dex::pools::discover_v4::from_key;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::v4_native;

/// Все логи Initialize Uniswap V4 из записи (ответы eth_getLogs).
fn initialize_logs() -> Vec<Log> {
    let raw =
        std::fs::read_to_string("tests/data/executor_v5_live_2026-11-21/raw_rpc.json").unwrap();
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
fn native_initialize_takes_wrapped_in_key_order() {
    let f = families::make("uniswap-v4-t-native", "uniswap_v4").unwrap();
    assert!(v4_native::applies(f));
    let w = wrapped();
    let (mut native, mut plain) = (0, 0);
    for log in initialize_logs() {
        let e = IUniswapV4::Initialize::decode_log_data(&log.inner.data).unwrap();
        let key = PoolKey::Uniswap(UniswapPoolKeyData {
            currency0: e.currency0,
            currency1: e.currency1,
            fee: e.fee.to(),
            tick_spacing: e.tickSpacing,
            hooks: e.hooks,
        });
        assert_eq!(key.id(), e.id, "PoolId ключа из записанного события");
        let found = from_key(
            f,
            log.inner.address,
            e.id,
            key.clone(),
            Some(e.tickSpacing.as_i32()),
            None,
        );
        if e.currency0.is_zero() {
            native += 1;
            let got = v4_native::substitute(found.clone(), Some(w)).unwrap();
            assert_eq!((got.token0, got.token1, got.coin), (w, e.currency1, w));
            assert!(matches!(&got.key, Some(PoolKey::Uniswap(k)) if k.currency0.is_zero()));
            assert_eq!(got.key.as_ref().map(|k| k.id()), Some(e.id));
            assert!(v4_native::substitute(found.clone(), None).is_err());
            let mut same = found;
            same.token1 = w;
            assert!(v4_native::substitute(same, Some(w)).is_err());
        } else {
            plain += 1;
            let got = v4_native::substitute(found, Some(w)).unwrap();
            assert_eq!((got.token0, got.token1), (e.currency0, e.currency1));
        }
    }
    assert!(native > 0, "в записи есть пулы с нативной currency0");
    assert!(plain > 0, "в записи есть пулы без нативной");
}
