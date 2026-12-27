//! Файл: tests/cycle_rates_638.rs
//! Что делает: решение 638-1 — курсы круга вселенной у плана, живой и сухой сделки берутся одним правилом
//! (quote/cycle_rates.rs), на парах Uniswap V2 Ethereum записи бота 24.12 (tests/universe_attach_common):
//! - пара «WETH — USDT» есть только у рынка, остальные — у вселенной: курс есть у всех, для баз USDT, WETH и USDC (до 638-1
//!   сделка получала NoRoute до отправки, а план и сухая сделка — нет);
//! - живой пары нет нигде: без прохода — NoRoute у всех; проход курс запомнил — он у всех и без «наблюдения» (бюджета чаевых
//!   от прибыли нет); старше feed.stale_after_ms — StaleData у всех, причина названа.
//!
//! До пробы eth_simulateV1 запись не доводит: оба её круга в убыток, а сделка с выходом не больше входа отказывает раньше
//! курсов (exec/cycle_trade.rs) — нужна запись прибыльного круга.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, universe_attach_common}, arb::venues::bsc_dex::{parts, quote}.

mod route_common;
mod universe_attach_common;

use std::time::Duration;

use alloy_primitives::{Address, U256, address};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::PoolRef;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::quote::{Quoting, cycle_cost, rate, usd_path};
use universe_attach_common::{CIRCLE, entry, place, record, rows};

const USDT: Address = address!("0xdac17f958d2ee523a2206206994597c13d831ec7");
const WETH: Address = address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");
const USDC: Address = address!("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48");

type Three = (Decimal, Decimal, Decimal);

/// Курсы плана (они же — сухой сделки) и живой сделки: одни и те же числа или один и тот же отказ.
async fn both(q: &Quoting, base: Address) -> Result<Three, GatewayError> {
    let plan = cycle_cost::rates(q, base).await;
    let deal = cycle_cost::rates_observed(q, base).await;
    let nums = |r: cycle_cost::Rates| (r.base_usdt, r.bnb_usdt, r.bnb_in_base);
    match (plan, deal) {
        (Ok(a), Ok((b, _))) => {
            assert_eq!(nums(a), nums(b), "план и сделка считают по разным курсам");
            Ok(nums(a))
        }
        (Err(a), Err(b)) => {
            assert_eq!(a.code, b.code, "план: {}; сделка: {}", a.message, b.message);
            Err(b)
        }
        (a, b) => panic!("план и сделка разошлись: {a:?} / {b:?}"),
    }
}

#[tokio::test]
async fn plan_live_and_dry_trade_share_one_rate_rule() {
    let p = place().await;
    let rec = record();
    for (t, v) in rec["tokens"].as_object().unwrap() {
        p.tokens.remember_decimals(t.parse().unwrap(), v["decimals"].as_u64().unwrap() as u8);
    }
    // У рынка — только «WETH — USDT», у вселенной — остальные пары записи.
    let market = PoolRef::Contract(CIRCLE[0]);
    let all: Vec<_> = rec["pools"].as_array().unwrap().iter().zip(rows(&rec)).map(|(x, l)| entry(x, &l)).collect();
    let (theirs, own): (Vec<_>, Vec<_>) = all.into_iter().partition(|e| e.pool.reference == market);
    theirs.into_iter().for_each(|e| p.registry.put(e));
    let u = p.universe();
    own.into_iter().for_each(|e| u.reg.put(e));
    let q = p.quoting_of(&u, false);
    assert!(q.reg.pair_arcs(WETH, USDT).is_empty(), "сцена: своей пары нет");

    let one = U256::from(10).pow(U256::from(18));
    let units = rate::to_usdt(&p.ctx, &p.registry, USDT, WETH, one).unwrap();
    let weth = Decimal::new(i64::try_from(units).unwrap(), 6);
    // Решение 720: живой пул сам по себе курса сделке не даёт — только проход, а он через проверенные пулы.
    for t in [USDT, WETH, USDC] {
        assert_eq!(both(&q, t).await.unwrap_err().code, ErrorCode::NoRoute, "проход эту базу не оценивал");
    }
    let near = Decimal::new(999, 3);
    for (t, x) in [(USDT, Decimal::ONE), (WETH, weth), (USDC, near)] {
        usd_path::remember(p.ctx.place.id, t, x, weth);
    }
    assert_eq!(both(&q, USDT).await.unwrap(), (Decimal::ONE, weth, weth));
    assert_eq!(both(&q, WETH).await.unwrap(), (weth, weth, Decimal::ONE));
    assert_eq!(both(&q, USDC).await.unwrap(), (near, weth, weth / near));

    // Живой пары нет ни у кого — курс прохода тот же, наблюдения нет.
    p.registry.update(&market, |e| e.valid = false).unwrap();
    assert_eq!(both(&q, USDT).await.unwrap(), (Decimal::ONE, weth, weth));
    assert!(cycle_cost::rates_observed(&q, USDT).await.unwrap().1.is_none(), "у запасного курса наблюдения нет");
    p.ctx.settings.set("feed.stale_after_ms", Scope::Venue("eth_dex".into()), Some(json!(1)), "тест").await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let e = both(&q, USDT).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::StaleData);
    assert!(e.message.contains("feed.stale_after_ms"), "{}", e.message);
}
