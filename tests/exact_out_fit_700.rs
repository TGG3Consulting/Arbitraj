//! Файл: tests/exact_out_fit_700.rs
//! Что проверяет: решение 700 — пул без обратной формулы (DODO, записи tests/data/dodo_query):
//! - прошлая сделка другой монетой с тем же выходом (quote/after_book.rs) сдвигает наш обмен, а не считается нулём;
//! - вход на заданный выход (exact_out_fit::input_for — им считает quote/cycle_cash.rs) находится; предел не задан — None.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{pools, quote}. Моков нет.

mod route_common;

use std::sync::Arc;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

use arb::core::types::{PmmData, PoolKind, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::abi_dodo::IDodoPool;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::after_book::{Book, Step};
use arb::venues::bsc_dex::quote::{exact_out_fit, pool_quote};

fn decoded<C: SolCall>(v: &Value) -> C::Return {
    C::abi_decode_returns(&alloy_primitives::hex::decode(v.as_str().unwrap()).unwrap()).expect("ABI бота")
}

/// Пул записи под адресом монеты `coin`: базовая — монета, котируемая — расчётная.
fn entry(p: &Value, coin: Address) -> Entry {
    let s = decoded::<IDodoPool::getPMMStateForCallCall>(&p["getPMMStateForCall()"]);
    let fee = decoded::<IDodoPool::getUserFeeRateCall>(&p["getUserFeeRate"]);
    let pool: Address = p["pool"].as_str().unwrap().parse().unwrap();
    let mut e = route_common::base("dodo_dpp", None, pool, coin, Address::repeat_byte(0x22));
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

fn step(e: &Entry) -> Step {
    Step { entry: Arc::new(e.clone()), token_in: e.coin, token_out: e.usdt, dec_in: 18, dec_out: 18, usable: None }
}

/// Предел подбора площадки.
async fn set(ctx: &Ctx, v: Option<Value>) {
    let scope = Scope::Venue(ctx.venue().0.clone());
    ctx.settings.set(exact_out_fit::NAME, scope, v, "тест").await.unwrap();
}

#[tokio::test]
async fn a_past_sale_of_another_coin_moves_a_pool_without_an_inverse_formula() {
    let ctx = route_common::ctx().await;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/dodo_query/responses.json");
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut checked = 0;
    for p in rec["pools"].as_array().unwrap() {
        let (mine, other) = (entry(p, Address::repeat_byte(0x11)), entry(p, Address::repeat_byte(0x12)));
        let PoolState::Pmm(d) = &mine.pool.state else { panic!("PMM") };
        let (past, x) = (d.b / U256::from(50), d.b / U256::from(100));
        let out = |v: U256| pool_quote::swap(&ctx, &mine, mine.coin, true, v).ok().filter(|s| s.complete).map(|s| s.amount_out);
        let (Some(a), Some(b), Some(fresh)) = (out(past), out(past + x), out(x)) else { continue };
        if b <= a || fresh <= (b - a) + U256::from(1000) || a < U256::from(1_000_000u64) {
            continue; // пул на этих суммах не сдвигается или выход в единицах слишком мал для сравнения
        }
        let ours = || {
            let mut book = Book::default();
            book.foreign(&ctx, &step(&other), past, &[step(&mine).pair()]);
            book.ours(&ctx, &step(&mine), x).unwrap()
        };
        set(&ctx, None).await;
        assert_eq!(ours(), fresh, "подбор выключен — прошлая сделка не учтена, как раньше");
        assert_eq!(exact_out_fit::input_for(&ctx, &mine, mine.coin, a), None);
        set(&ctx, Some(json!(64))).await;
        let got = ours();
        let far = got.abs_diff(b - a);
        assert!(got < fresh && far <= (b - a) / U256::from(10_000) + U256::ONE, "{got} против {} (без сдвига {fresh})", b - a);
        let paid = exact_out_fit::input_for(&ctx, &mine, mine.coin, a).expect("вход на заданный выход");
        assert!(paid <= past && out(paid).unwrap() >= a);
        checked += 1;
    }
    assert!(checked >= 1, "ни одного пула записи не проверено");
}
