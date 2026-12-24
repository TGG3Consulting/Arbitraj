//! Файл: tests/venue_tips_643.rs
//! Что делает: решение 643 — чаевые покупки по матрице площадки (closed/{tip_rule, price}.rs) ценой за газ. Проверяет: границы
//! ступеней и пустую верхнюю; прибыль ниже первой ступени; оба предела; чаевые не съедают порог; матрица и доля вместе не
//! платятся; выключенная матрица — прежняя доля; без границы 591 процент берётся от плановой прибыли; BSC матрицу не читает.
//! Кто вызывает: cargo test. От чего зависит: tests/{private_buy_common, private_buy_price_common}. Настройки: числа сцены.

mod buy_bound_common;
mod private_buy_common;
mod private_buy_price_common;
mod route_common;

use std::sync::Arc;

use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::gateway::tip_budget;
use arb::settings::scope::Scope;
use arb::settings::tip_matrix::Matrix;
use arb::venues::bsc_dex::closed::builders;
use arb::venues::bsc_dex::closed::price::{self, Rules};
use arb::venues::bsc_dex::closed::tip_rule::Pay;
use arb::venues::bsc_dex::exec::txs::Env;
use buy_bound_common::{bounded, d};
use private_buy_common::{BSC, builders_on, scene, set};
use private_buy_price_common::{PROFIT, budget, order, pools, sent, tip_of, venue};

/// Нижние чаевые сцены (send.priority_fee_gwei = 0,1), wei за газ.
const FLOOR: u128 = 100_000_000;
/// Ответ узла сцены на eth_estimateGas; лимит — с запасом 20 %.
const USED: u64 = 0x2b7e6;

fn table() -> Value {
    json!([{"from": "0.2", "to": "0.5", "pct": "10"}, {"from": "0.5", "to": null, "pct": "20"}])
}

/// Порог закрытой покупки 0,3; матрица `rows`, включена ли; доля 10 % с пределом суммы 0,1.
async fn tips(env: &Env, rows: Value, on: bool) {
    for (n, v) in [
        ("exec.dex_slippage_pct", json!("0.5")), ("send.private_buy_min_usd", json!("0.3")), ("send.private_buy_min_pct", json!("0")),
        ("send.tip_cap_gwei", json!("100")), ("send.tip_matrix", rows), ("send.tip_matrix_enabled", json!(on)),
    ] {
        venue(env, n, v).await;
    }
}

/// Ступени: ОТ включается, ДО нет, последняя без верхней границы; ниже первой — ноль. Порог: после чаевых не меньше него.
#[test]
fn a_step_is_a_share_of_the_whole_profit() {
    let m = bounded();
    let b = budget(&m, Some("3000"));
    let pay = |max: Option<&str>| Pay::Matrix(Arc::new(Matrix::parse(&table()).unwrap()), max.map(d));
    for (profit, usd) in [
        ("0.1999", None), ("0.2", Some("0.02")), ("0.4999", Some("0.04999")), ("0.5", Some("0.1")), ("1000", Some("200")),
    ] {
        assert_eq!(pay(None).usd(d(profit), Decimal::ZERO, &b), usd.map(d), "{profit}");
    }
    // Предел суммы — если задан.
    assert_eq!(pay(Some("0.03")).usd(d("0.5"), Decimal::ZERO, &b), Some(d("0.03")));
    // Прибыль 0,5, чаевые 0,1: порог 0,4 держится ровно, выше — чаевых нет.
    assert_eq!(pay(None).usd(d("0.5"), d("0.4"), &b), Some(d("0.1")));
    assert_eq!(pay(None).usd(d("0.5"), d("0.41"), &b), None);
    // Курс монеты газа взят на объёме меньше чаевых — чаевых нет.
    let thin = tip_budget::ProfitBudget { rate_capacity_usdt: Some(d("0.09")), ..b };
    assert_eq!(pay(None).usd(d("0.5"), Decimal::ZERO, &thin), None);
    // Доля — от прибыли сверх порога, как раньше.
    assert_eq!(Pay::Share(d("10"), d("0.1")).usd(d("0.5"), d("0.3"), &thin), Some(d("0.02")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_matrix_pays_the_builder_by_gas_price() {
    let p = pools().await;
    let m = bounded();
    let share = [("send.buy_tip_share_pct", "10"), ("send.buy_tip_max_usd", "0.1")];
    // Матрица; матрица вместе с заданной долей — платится одна матрица, предел суммы общий; выключена — доля.
    for (name, on, rows, usd) in [
        ("matrix", true, &share[..0], d(PROFIT) * d("0.2")),
        ("both", true, &share[..], d("0.1")),
        ("off", false, &share[..], (d(PROFIT) - d("0.3")) * d("0.1")),
    ] {
        let (w, env, _) = builders_on(&format!("tips643-{name}")).await;
        tips(&env, table(), on).await;
        for (n, v) in rows {
            venue(&env, n, json!(v)).await;
        }
        let (b, tx) = sent(&env, &w, &p, Some("3000"), 5).await.unwrap_or_else(|e| panic!("{}", e.message));
        let (tip, gas) = tip_of(&tx);
        let paid = |gas: u64| Decimal::from(tip - FLOOR) * Decimal::from(gas) * d("3000") / d("1000000000000000000");
        // Потрачен газ по оценке — заплачен ровно процент владельца; ушёл весь лимит — больше на запас лимита, не дальше.
        assert!(paid(USED) <= usd && usd - paid(USED) < d("0.000001"), "{name}: {} из {usd}", paid(USED));
        assert!(paid(gas) <= usd * d("1.20001"), "{name}");
        // Широкий минимум посчитан с этими чаевыми: на нём прибыль после них не ниже send.private_buy_min_usd.
        assert!(m.profit_at(b.coins(), m.qty * m.avg).unwrap() - usd >= d("0.3"), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn limits_leave_the_floor_tip_and_the_trade_goes_on() {
    let p = pools().await;
    let high = json!([{"from": "0", "to": null, "pct": "90"}]);
    let above = json!([{"from": "5", "to": null, "pct": "20"}]);
    // Предел за газ; его нет; чаевые съели бы порог; прибыль ниже первой ступени; строители выключены — открытый канал.
    for (name, rows, cap, open, want) in [
        ("cap", table(), Some("0.15"), false, 150_000_000),
        ("nocap", table(), None, false, FLOOR),
        ("floor", high, Some("100"), false, FLOOR),
        ("below", above, Some("100"), false, FLOOR),
        ("open", table(), Some("100"), true, FLOOR),
    ] {
        let (w, env, _) = builders_on(&format!("tips643-{name}")).await;
        tips(&env, rows, true).await;
        let at = Scope::Venue(env.ctx.place.id.into());
        env.ctx.settings.set("send.tip_cap_gwei", at, cap.map(|c| json!(c)), "тест").await.unwrap();
        for b in builders::ALL.iter().filter(|_| open) {
            set(&env.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(false)).await;
        }
        let n = if open { 1 } else { 5 };
        let (_, tx) = sent(&env, &w, &p, Some("3000"), n).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(tip_of(&tx).0, want, "{name}");
    }
}

/// Покупка без границы 591 (Base, Arbitrum): процент — от плановой прибыли, как в BSC. Площадка BSC матрицу не читает.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_bound_the_planned_profit_counts() {
    let m = bounded();
    let (_w, env, _) = builders_on("tips643-plan").await;
    tips(&env, table(), true).await;
    let rules = Rules::read(&env.ctx, false, true);
    let run = async {
        price::apply(&rules, &order(&env, &m), (m.qty * m.avg, m.qty), 9, &[], d("0.995"), &mut [])
    };
    let (tip, min) = tip_budget::scope(Some(budget(&m, Some("3000"))), run).await;
    assert_eq!((tip.map(|t| t.usd), min), (Some(d(PROFIT) * d("0.2")), None));

    let (_w, _, bsc, _) = scene(BSC, "tips643-bsc").await;
    venue(&bsc, "send.tip_matrix", table()).await;
    venue(&bsc, "send.tip_matrix_enabled", json!(true)).await;
    assert!(bsc.ctx.settings.venue_tips("bsc_dex").is_none() && !Rules::read(&bsc.ctx, false, true).tips());
}
