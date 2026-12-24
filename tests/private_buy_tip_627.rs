//! Файл: tests/private_buy_tip_627.rs
//! Что делает: решение 627 — чаевые покупки от прибыли сверх порога (closed/price.rs) в подписанной транзакции. Проверяет:
//! доля не задана — нижние; задана — доля, предел суммы, предел за газ; прибыль на минимуме после чаевых не ниже порога;
//! курса монеты газа нет — нижние, сделка идёт; открытый канал Ethereum чаевых не поднимает.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_price_common, private_buy_common. Настройки: числа сцены.

mod buy_bound_common;
mod private_buy_common;
mod private_buy_price_common;
mod route_common;

use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders;
use arb::venues::bsc_dex::closed::price::{Rules, Tip};
use arb::venues::bsc_dex::exec::txs::Env;
use buy_bound_common::{bounded, d};
use private_buy_common::{builders_on, set};
use private_buy_price_common::{PROFIT, pools, sent, tip_of, venue};

/// Нижние чаевые сцены (send.priority_fee_gwei = 0,1), wei за газ.
const FLOOR: u128 = 100_000_000;

/// Настройки: порог 0,3 USDT, доля 10 %, предел суммы `max`, предел за газ `cap`.
async fn tips(env: &Env, max: &str, cap: Option<&str>) {
    let rows = [
        ("exec.dex_slippage_pct", "0.5"), ("send.private_buy_min_usd", "0.3"), ("send.private_buy_min_pct", "0"),
        ("send.buy_tip_share_pct", "10"), ("send.buy_tip_max_usd", max),
    ];
    for (n, v) in rows.into_iter().chain(cap.map(|c| ("send.tip_cap_gwei", c))) {
        venue(env, n, json!(v)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_of_the_profit_above_the_floor_goes_to_the_builder() {
    let p = pools().await;
    let m = bounded();
    let share = (d(PROFIT) - d("0.3")) * d("0.1");
    for (name, max, usd) in [("share", "0.1", share), ("max", "0.02", d("0.02"))] {
        let (w, env, _) = builders_on(&format!("tip-{name}")).await;
        tips(&env, max, Some("3")).await;
        let (b, tx) = sent(&env, &w, &p, Some("3000"), 5).await.unwrap_or_else(|e| panic!("{}", e.message));
        let (tip, gas) = tip_of(&tx);
        // Заплатит не больше посчитанного, недобор — только округление до wei за газ.
        let paid = Decimal::from(tip - FLOOR) * Decimal::from(gas) * d("3000") / d("1000000000000000000");
        assert!(paid <= usd && usd - paid < d("0.000001"), "{name}: {paid} из {usd}");
        // Прибыль на минимуме выхода после чаевых держит порог широкого минимума.
        assert!(m.profit_at(b.coins(), m.qty * m.avg).unwrap() - usd >= d("0.3"));
        assert!(b.coins() < m.qty * d("0.995"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_budget_means_floor_tips_and_the_trade_goes_on() {
    let p = pools().await;
    // Предел за газ; предела нет; курса монеты газа нет.
    for (name, cap, native, want) in [
        ("cap", Some("0.15"), Some("3000"), 150_000_000),
        ("nocap", None, Some("3000"), FLOOR),
        ("nonative", Some("3"), None, FLOOR),
    ] {
        let (w, env, _) = builders_on(&format!("tip-{name}")).await;
        tips(&env, "0.1", cap).await;
        let (_, tx) = sent(&env, &w, &p, native, 5).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(tip_of(&tx).0, want, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_open_channel_of_ethereum_never_pays_more() {
    let p = pools().await;
    let (w, env, _) = builders_on("tip-open").await;
    tips(&env, "0.1", Some("3")).await;
    for b in &builders::ALL {
        set(&env.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(false)).await;
    }
    let (_, tx) = sent(&env, &w, &p, Some("3000"), 1).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(tip_of(&tx).0, FLOOR);
}

/// Base и Arbitrum: чаевые за газ — по газу плана с запасом лимита; доля без предела суммы не действует; старый курс — нижние.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn planned_gas_gives_the_price_before_the_limit_is_known() {
    let (_w, env, _) = builders_on("tip-plan").await;
    venue(&env, "send.buy_tip_share_pct", json!("10")).await;
    assert!(!Rules::read(&env.ctx, false, true).tips(), "предел суммы не задан");
    tips(&env, "0.1", Some("3")).await;
    assert!(Rules::read(&env.ctx, false, true).tips());
    let mut t = Tip { usd: d("0.06"), native: d("3000"), expires: Instant::now() + Duration::from_secs(60) };
    // 0,00002 ETH на 200 000 × 1,2 газа.
    let per_gas = 20_000_000_000_000u128 / 240_000;
    assert_eq!(t.per_gas(&env.ctx, 200_000), Some(FLOOR + per_gas));
    assert_eq!(t.per_gas(&env.ctx, 0), None);
    t.expires = Instant::now();
    assert_eq!(t.per_gas(&env.ctx, 200_000), None);
}
