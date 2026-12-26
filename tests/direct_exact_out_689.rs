//! Файл: tests/direct_exact_out_689.rs
//! Что проверяет: решение 689 — покупка в одном пуле с расчётной монетой (quote/direct.rs calc: им считает и котировка «одного пула», и
//! пересчёт перед отправкой exec/live.rs) у пула без обратной формулы подбирает вход, а не отказывает. Живой случай 26.12.2026, бот
//! BSC: 38 покупок ZKC подряд через dodo-dpp — «DODO: точный выход не поддерживается».
//! - записанные пулы DODO (tests/data/dodo_query): вход не хуже записанного, выход не меньше нужного, продажа — как была;
//! - предел подбора не задан — прежний отказ с причиной.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{pools, quote}. Моков нет.

mod route_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{PmmData, PoolKind, PoolState, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::pools::abi_dodo::IDodoPool;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::exact_out_fit;
use arb::venues::bsc_dex::quote::{direct, select::Usable};

const DEC: u8 = 18;

fn decoded<C: SolCall>(v: &Value) -> C::Return {
    C::abi_decode_returns(&alloy_primitives::hex::decode(v.as_str().unwrap()).unwrap()).expect("ABI бота")
}

/// Пул записи: монета — базовая, расчётная — котируемая.
fn entry(p: &Value) -> Entry {
    let s = decoded::<IDodoPool::getPMMStateForCallCall>(&p["getPMMStateForCall()"]);
    let fee = decoded::<IDodoPool::getUserFeeRateCall>(&p["getUserFeeRate"]);
    let (coin, cash) = (Address::repeat_byte(0x11), Address::repeat_byte(0x22));
    let pool: Address = p["pool"].as_str().unwrap().parse().unwrap();
    let mut e = route_common::base("dodo_dpp", None, pool, coin, cash);
    e.pool.kind = PoolKind::Pmm;
    e.pool.state = PoolState::Pmm(Box::new(PmmData {
        i: s.i,
        k: s.K,
        b: s.B,
        q: s.Q,
        b0: s.B0,
        q0: s.Q0,
        r: s.R.to::<u8>(),
        lp_fee_rate: fee.lpFeeRate,
        mt_fee_rate: fee.mtFeeRate,
        base_is_token0: e.pool.token0 == coin,
    }));
    e
}

fn usable() -> Usable {
    Usable {
        one_share_only: false,
        gas: 1,
        hook_pct: Decimal::ZERO,
        tax_pct: Decimal::ZERO,
        hook: Default::default(),
    }
}

#[tokio::test]
async fn dodo_is_bought_directly() {
    let ctx = route_common::ctx().await;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/dodo_query/responses.json");
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let scope = Scope::Venue(ctx.venue().0.clone());
    let mut samples = Vec::new();
    for p in rec["pools"].as_array().unwrap() {
        for q in p["quotes"].as_array().unwrap().iter().filter(|q| q["side"] == "quote") {
            let paid = U256::from_str_radix(q["in"].as_str().unwrap(), 10).unwrap();
            let raw = alloy_primitives::hex::decode(q["out"].as_str().unwrap()).unwrap();
            let got = U256::from_be_slice(&raw[..32]);
            // На этом входе пул отдаёт весь резерв — известный отказ расчёта (решение 623).
            if got > U256::from(1_000u64) && paid != U256::from(500_000_000_863_011u64) {
                let e = entry(p);
                samples.push((e, paid, got));
            }
        }
    }
    assert!(samples.len() >= 5, "образцов {}", samples.len());
    let buy = |e: &Entry, got: U256| {
        let qty = num::to_decimal(got, DEC).unwrap();
        direct::calc(&ctx, e, &usable(), Side::Buy, qty, (DEC, DEC))
    };
    ctx.settings.set(exact_out_fit::NAME, scope.clone(), None, "тест").await.unwrap();
    let why = buy(&samples[0].0, samples[0].2).unwrap_err().message;
    assert!(why.contains("точный выход не поддерживается"), "предел не задан — прежний отказ: {why}");
    ctx.settings.set(exact_out_fit::NAME, scope, Some(json!(64)), "тест").await.unwrap();
    for (e, paid, got) in &samples {
        let (s, _, cash) = buy(e, *got).unwrap_or_else(|x| panic!("{}: {}", e.pool.reference.address(), x.message));
        assert!(s.complete && s.amount_out >= *got, "{} < {got}", s.amount_out);
        // Не хуже записанного входа: заплатили не больше или получили столько же с точностью до единицы.
        let same = s.amount_out <= *got + U256::ONE;
        assert!(s.amount_in <= *paid || same, "вход {} против {paid}, выход {}", s.amount_in, s.amount_out);
        assert_eq!(Some(cash), num::to_decimal(s.amount_in, DEC));
    }
}
