//! Файл: tests/buy_bound_591.rs
//! Что делает: решение 591 — граница цены покупки DEX по порогу прибыли, минимум выхода на записи BELDEX
//! 03.12.2026 (план, стакан BingX, шаг 0.1, пороги 0.05 USDT и 0.01 %). Это формула на записанном плане и стакане, а не
//! пойманная сделка: рост входа подставлен. Отказы — записи tests/data/cand_rejects_2026-11-16. Затрат в монете сделки (K)
//! в записях нет: где K > 0, он подставлен и назван.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{buy_bound, buy_bound_read}, arb::gateway::frozen. Моков нет.

mod buy_bound_common;

use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::buy_bound::{bound, coin_costs, full_profit, model as build, money, tighter};
use arb::core::buy_bound_read::spend_of;
use arb::core::deal::Deal;
use arb::core::types::PriceLevel;
use arb::gateway::frozen::walk;

use buy_bound_common::{asset, beldex, bounded, calc, d, dec, model, read};

/// Прибыль по записанному стакану: продаётся целое число шагов из x монет, затраты и запас r — плана.
fn by_book(x: Decimal, paid: Decimal) -> Decimal {
    let v = beldex();
    let bids: Vec<PriceLevel> = v["bids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| PriceLevel {
            price: dec(&b[0]),
            qty: dec(&b[1]),
        })
        .collect();
    let step = dec(&v["symbol"]["stepSize"]);
    let (_, gross) = walk(&bids, (x / step).floor() * step);
    gross - paid - dec(&v["costs_usdt"])
}

#[test]
fn bound_is_the_price_where_plan_profit_equals_the_floor() {
    let m = bounded();
    let over = (m.bound / m.avg - Decimal::ONE) * Decimal::ONE_HUNDRED;
    assert_eq!(over.round_dp(4), d("1.4487"));
    let at = |w: Decimal| full_profit(&m, w).unwrap();
    assert!(at(m.bound) >= d("0.05"), "{}", at(m.bound));
    assert!(at(m.bound + d("0.000000000000000001")) < d("0.05"));
}

#[test]
fn bound_never_exceeds_the_setting_or_the_money() {
    let one = bound(model(d("0.05")), Decimal::ONE, d("300")).unwrap();
    assert!(one.bound <= one.avg * d("1.01") && one.bound > one.avg * d("1.0099"));
    let short = bound(model(d("0.05")), d("20"), d("57.5")).unwrap();
    assert!(short.qty * short.bound <= d("57.5") && short.bound > short.avg);
    let zero = bound(model(d("0.05")), Decimal::ZERO, d("300")).unwrap();
    assert_eq!(zero.bound, zero.avg);
}

#[test]
fn a_thin_plan_gets_a_bound_near_the_plan_and_below_the_old_one() {
    let m = bound(model(d("0.878")), d("20"), d("300")).unwrap();
    assert!(m.bound >= m.avg && m.bound < m.avg * d("1.005"));
}

#[test]
fn a_plan_below_the_floor_or_without_money_gets_no_order() {
    let low = bound(model(d("0.88")), d("20"), d("300")).unwrap_err();
    assert!(low.contains("граница цены по порогу прибыли"), "{low}");
    assert!(bound(model(d("0.05")), d("20"), d("57")).is_err());
}

/// Записанные отказы кандидатов: прибыль отрицательная — границы нет; затрат в монете сделки нет. Шаг пары в записи не
/// сохранён: на отказ он не влияет, взят порядок записанного объёма.
#[test]
fn recorded_rejects_get_no_bound() {
    fn find(v: &Value, id: u64) -> Option<&Value> {
        if v.get("rowid").and_then(Value::as_u64) == Some(id) {
            return Some(v);
        }
        match v {
            Value::Object(o) => o.values().find_map(|x| find(x, id)),
            Value::Array(a) => a.iter().find_map(|x| find(x, id)),
            _ => None,
        }
    }
    let all = read("cand_rejects_2026-11-16/cases.json");
    for id in [2169636, 2392487, 2392484] {
        let r = find(&all, id).unwrap();
        let mut plan = r.clone();
        let lines = r["строки_затрат"].as_array().unwrap().iter().map(|c| {
            json!({"kind": c["вид"], "stage": c["этап"], "amount": c["сумма"], "asset": c["актив"],
                   "usdt": null, "in_price": c["в_цене"], "in_qty": c["в_объёме"]})
        });
        plan["costs"] = lines.collect();
        let ticker = r["направление"]["asset"]["ticker"].as_str().unwrap();
        let c = calc(&plan, ticker);
        assert_eq!(
            coin_costs(&c.costs, ticker, true),
            Some(Decimal::ZERO),
            "{id}"
        );
        let m = build(&c, d("0.01"), (d("0.005"), d("0.01"))).unwrap();
        assert!(bound(m, d("20"), d("300")).is_err(), "{id}");
    }
}

#[test]
fn minimum_keeps_the_floor_on_the_recorded_book() {
    let m = bounded();
    for (rise, want) in [("1", "869.5"), ("1.25", "871.6"), ("1.4", "872.8")] {
        let paid = m.qty * m.avg * (Decimal::ONE + d(rise) / Decimal::ONE_HUNDRED);
        let q = m.q_min(paid).unwrap();
        assert_eq!(q.normalize(), d(want), "+{rise}%");
        assert!(m.profit_at(q, paid).unwrap() >= d("0.05"));
        assert!(by_book(q, paid) >= m.profit_at(q, paid).unwrap());
        assert!(m.profit_at(q - m.step, paid).unwrap() < d("0.05"));
        let old = (paid / m.bound).max(m.qty * d("0.995"));
        assert!(
            old < q && by_book(old, paid) < d("0.05"),
            "прежнего минимума мало"
        );
    }
    // Почему не пропорция «выручка · x / q»: она даёт 869.4978 монеты, продать можно только 869.4.
    let paid = m.qty * m.avg * d("1.01");
    assert_eq!(by_book(d("869.5"), paid).round_dp(4), d("0.0514"));
    assert_eq!(by_book(d("869.4978"), paid).round_dp(4), d("0.0445"));
}

#[test]
fn a_price_inside_the_bound_never_needs_more_than_the_order() {
    let m = bounded();
    let (lo, hi) = (m.qty * m.avg * d("0.97"), m.qty * m.bound);
    for i in 0..200 {
        let paid = lo + (hi - lo) * Decimal::from(i) / Decimal::from(200);
        assert!(m.q_min(paid).unwrap() <= m.qty, "{paid}");
    }
    assert!(m.q_min(hi + d("0.01")).unwrap() > m.qty);
}

/// Вход ровно q·W (деление paid / W округляет и вверх): минимум — весь объём, не больше ни на единицу. План у самого
/// порога и M = 0 — граница равна средней плана.
#[test]
fn a_price_exactly_at_the_bound_takes_the_whole_order() {
    for i in 0..400 {
        let floor = d("0.05") + d("0.002") * Decimal::from(i);
        let m = bound(model(floor), d("20"), d("300")).unwrap();
        let zero = bound(model(floor), Decimal::ZERO, d("300")).unwrap();
        for m in [m, zero] {
            let paid = m.qty * m.bound;
            assert!(m.least(paid).unwrap() <= m.qty, "{floor}");
            assert!(m.profit_at(m.qty, paid).unwrap() >= floor - d("0.000000000000000001"));
            assert!(m.least(paid + d("0.000001")).unwrap() > m.qty || m.bound == m.avg);
        }
    }
}

/// K подставлен (записи с затратами в монете нет): прибыль на минимуме не ниже порога и при нём.
#[test]
fn coin_costs_are_covered_by_the_minimum() {
    let mut m = model(d("0.05"));
    m.coin = d("5");
    m.fixed -= m.coin * m.avg;
    let m = bound(m, d("20"), d("300")).unwrap();
    assert!(m.bound < bounded().bound);
    for i in 0..100 {
        let paid = m.qty * (m.avg + (m.bound - m.avg) * Decimal::from(i) / Decimal::from(100));
        let q = m.q_min(paid).unwrap().max(paid / m.bound);
        assert!(m.profit_at(q, paid).unwrap() >= d("0.05"), "{i}");
    }
}

#[test]
fn money_limits_only_the_extra_spend() {
    let (cap, spend) = (d("80"), d("60"));
    assert_eq!(money(cap, spend, None, d("50")), cap);
    assert_eq!(money(cap, spend, Some(d("100")), Decimal::ZERO), cap);
    assert_eq!(money(cap, spend, Some(d("100")), d("30")), d("70"));
    assert_eq!(money(cap, spend, Some(d("100")), d("90")), spend);
}

#[test]
fn spend_of_another_purchase_comes_from_its_recorded_plan() {
    let c = calc(&beldex(), "BELDEX");
    let plan = serde_json::to_value(&c).unwrap();
    let deal = Deal::new("x".into(), c.direction.clone(), plan, c.profit_usd);
    assert_eq!(deal.direction.asset, asset("BELDEX"));
    assert_eq!(spend_of(&deal, Decimal::ZERO), c.spend_max);
    assert_eq!(spend_of(&deal, d("20")), c.invested * d("1.2"));
}

#[test]
fn tighter_checks_are_named_with_their_numbers() {
    let t = tighter(d("5"), Some(d("0.5")), Some(d("20"))).unwrap();
    assert!(
        t.contains("dex.quoter_max_diff_pct = 0.5%") && !t.contains("verify."),
        "{t}"
    );
    assert_eq!(tighter(d("5"), Some(d("5")), Some(d("20"))), None);
    assert_eq!(tighter(d("5"), None, None), None);
}
