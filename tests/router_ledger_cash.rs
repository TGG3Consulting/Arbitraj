//! Файл: tests/router_ledger_cash.rs
//! Что делает: решение 580 — тесты Т3 и Т6 проекта (dexdex-notes/sashimi/design.md, п. 12) на записях SashimiSwap
//! Ethereum (блок 26 494 988). Т3 — касса в пути одним правилом: 56 цепочек кошельков «покупка → продажа» одной пары как
//! цикл через cycle::eval (предпроход кассы: потолок последней ноги = касса + вход) проходят все; тот же расчёт без
//! предпрохода (route_calc::eval) проходит только там, где продажа укладывается в кассу снимка. Р2-2: route_calc не
//! переносит состояние пары между двумя ногами — утверждается только «проходит / не проходит», не равенство nominal.
//! Сплит — без двойного вычитания: вторая доля на состоянии после первой (потолок − out1), бюджет out1 + out2 ≤ кассы.
//! Т6 — таблица потребителей на паре UNI/WETH 0xe24b… (обе стороны): значение, не ошибка «не того вида».
//! Кто вызывает: cargo test.
//! От чего зависит: tests/router_ledger_common, arb::venues::bsc_dex::{pools, quote}. Моков нет.

use std::str::FromStr;

use alloy::sol_types::SolCall;
use alloy_primitives::U256;
use rust_decimal::Decimal;

use arb::core::types::{PoolState, Side};
use arb::venues::bsc_dex::node::abi_dex::IV2Router;
use arb::venues::bsc_dex::pools::graph::Edge;
use arb::venues::bsc_dex::quote::{cycle, cycle_rate, depth_band, ledger_cash, pool_after, pool_quote, quoter_calls, route_calc, steps};

mod router_ledger_common;
use router_ledger_common as rl;

/// Сумма записи как Decimal (десятичность ног 0 — минимальные единицы). Ошибок нет.
fn dec(v: U256) -> Decimal {
    Decimal::from_str(&v.to_string()).unwrap()
}

/// Т3: цепочки кошельков «покупка → продажа» одной пары — с зачётом входа проходят все, без зачёта только одна.
#[tokio::test]
async fn t3_cycle_credit_through_eval() {
    let ctx = rl::ctx("t3", "v2_router_ledger_v5").await;
    let (d, w) = (rl::registry(), rl::wallets());
    let (mut chains, mut with, mut without) = (0, 0, 0);
    for row in w["wallets"].as_array().unwrap() {
        if row["buy"]["stage"] != "paid" || row["sell"]["stage"] != "paid" {
            continue;
        }
        let m = rl::pool(&d, row["pool"].as_str().unwrap());
        let e = rl::entry(&d, m, "v2_router_ledger_v5");
        let input = rl::addr(&row["input"]);
        let other = if input == e.pool.token0 { e.pool.token1 } else { e.pool.token0 };
        let legs = [rl::leg(&e, input, other), rl::leg(&e, other, input)];
        let amount = dec(rl::units(&row["amount"]));
        chains += 1;
        with += usize::from(cycle::eval(&ctx, &legs, amount).is_ok());
        without += usize::from(route_calc::eval(&ctx, &legs, Side::Sell, amount, Decimal::ONE).is_ok());
    }
    assert_eq!((chains, with, without), (56, 56, 1));
}

/// Т3 (сплит): две доли выплаты UNI из одной кассы Router02 (14,07 UNI) — вторая на состоянии после первой; бюджет
/// считает out1 + out2 ≤ кассы и не вычитает out1 второй раз; сумма больше кассы — отказ.
#[tokio::test]
async fn t3_split_shares_one_cash_no_double_debit() {
    let ctx = rl::ctx("t3s", "v2_router_ledger_v5").await;
    let d = rl::registry();
    let e = rl::entry(&d, rl::pool(&d, rl::UNI_WETH), "v2_router_ledger_v5");
    let (uni, weth) = (e.pool.token0, e.pool.token1);
    let e18 = U256::from(10u64.pow(18));
    let sell = |e: &arb::venues::bsc_dex::pools::registry::Entry, out: U256| {
        let need = pool_quote::swap(&ctx, e, weth, false, out).unwrap().amount_in;
        (need, route_calc::eval(&ctx, &[rl::leg(e, weth, uni)], Side::Sell, dec(need), Decimal::ONE).unwrap())
    };
    let (in1, p1) = sell(&e, U256::from(6u8) * e18);
    let (_, next) = pool_after::apply(&ctx, &e, weth, in1).unwrap();
    let mut e2 = e.clone();
    e2.pool.state = next;
    let (_, p2) = sell(&e2, e18 * U256::from(5u8) / U256::from(2u8));
    let cash = rl::cash(&d, &rl::pool(&d, rl::UNI_WETH)["tokens"][0]);
    let paid = |p: &arb::venues::bsc_dex::quote::path::Path| p.hops[0].swapped.amount_out;
    assert!(paid(&p1) + paid(&p2) <= cash && paid(&p1) * U256::from(2u8) + paid(&p2) > cash);
    assert!(ledger_cash::fits(&[&p1, &p2]));
    let (_, big) = sell(&e, e18 * U256::from(17u8) / U256::from(2u8));
    assert!(ledger_cash::fits(&[&big]) && !ledger_cash::fits(&[&p1, &big]));
}

/// Т6: потребители на UNI/WETH 0xe24b… (сторона WETH — касса 0, сторона UNI — касса 14,07 UNI).
#[tokio::test]
async fn t6_consumers_table_both_sides() {
    let ctx = rl::ctx("t6", "v2_router_ledger_v5").await;
    let d = rl::registry();
    let e = rl::entry(&d, rl::pool(&d, rl::UNI_WETH), "v2_router_ledger_v5");
    let (uni, weth) = (e.pool.token0, e.pool.token1);
    let one = U256::from(10u64.pow(18));
    let (fill, next) = pool_after::apply(&ctx, &e, weth, one).unwrap();
    let PoolState::Ledger(n) = &next else { panic!("состояние после обмена — Ledger") };
    let PoolState::Ledger(s) = &e.pool.state else { unreachable!() };
    assert_eq!((n.cap[0], n.cash[0]), (s.cash[0] - fill.amount_out, s.cash[0]));
    assert_eq!((n.reserves[0], n.reserves[1]), (s.reserves[0] - fill.amount_out, s.reserves[1] + one));
    assert!(pool_after::apply(&ctx, &e, uni, U256::from(1000u32)).is_err());
    for t in [uni, weth] {
        assert_eq!(steps::fee_pct(&ctx, &e, t).unwrap(), Decimal::from_str("0.3").unwrap());
    }
    let edge = Edge { entry: e.clone(), a: uni, b: weth };
    assert!(cycle_rate::edge_rate(&ctx, &edge, weth).is_some());
    assert!(cycle_rate::edge_rate(&ctx, &edge, uni).is_none());
    let (buy, sell, _) = depth_band::band_units(&e, Decimal::from(2), &Err("не нужен".into())).unwrap();
    assert!(!buy.is_zero() && sell.is_zero());
    let (to, data) = quoter_calls::request(&ctx, &e, weth, one).unwrap();
    assert_eq!(to, rl::addr(&d["origin"]["router"]));
    let call = IV2Router::getAmountsOutCall::abi_decode(&data).unwrap();
    assert_eq!((call.amountIn, call.path), (one, vec![weth, uni]));
    let answer = IV2Router::getAmountsOutCall::abi_encode_returns(&vec![one, fill.amount_out]);
    assert_eq!(quoter_calls::decode(&e, &answer), Some(fill.amount_out));
}
