//! Файл: tests/buy_bound_wait_591.rs
//! Что делает: решение 591 — проверки, которым нужны записи сервера (docs/TASKS.md, решение 591). Записей ещё нет: тесты
//! отключены и включаются вместе с файлами tests/data/buy_bound_591/<имя>.json — список случаев
//! {"ticker", "plan" (deal.plan целиком), "step", "min_profit_usd", "min_profit_pct", "paid", "got" (квитанция покупки),
//! "proceeds" (выручка продажи по стакану плана)}.
//! Кто вызывает: cargo test -- --ignored.
//! От чего зависит: arb::core::buy_bound, tests/buy_bound_common. Моков нет.

mod buy_bound_common;

use rust_decimal::Decimal;

use arb::core::buy_bound::{bound, model};
use arb::core::buy_bound_read::spend_of;
use arb::core::deal::Deal;
use arb::gateway::buy_bound::Model;

use buy_bound_common::{calc, d, dec, read};

fn cases(name: &str) -> Vec<(Model, Decimal, Decimal)> {
    let all = read(&format!("buy_bound_591/{name}.json"));
    let one = |v: &serde_json::Value| {
        let c = calc(&v["plan"], v["ticker"].as_str().unwrap());
        let floor = (dec(&v["min_profit_usd"]), dec(&v["min_profit_pct"]));
        let m = model(&c, dec(&v["step"]), floor).unwrap();
        let m = bound(m, d("20"), d("1000000")).unwrap();
        (m, dec(&v["paid"]), dec(&v["got"]))
    };
    all.as_array().unwrap().iter().map(one).collect()
}

fn floor_holds(name: &str) {
    for (m, paid, got) in cases(name) {
        assert!(m.bound >= m.avg);
        let enough = m.q_min(paid).unwrap().max(paid / m.bound);
        if got >= enough {
            assert!(m.profit_at(got, paid).unwrap() >= m.floor(paid).unwrap());
        }
    }
}

#[test]
#[ignore = "нет записи"]
fn filled_purchases_keep_the_floor() {
    floor_holds("filled");
}

/// Монета сделки — монета газа: затраты в монете (K > 0).
#[test]
#[ignore = "нет записи"]
fn purchases_with_costs_in_the_coin_keep_the_floor() {
    assert!(
        cases("gas_coin")
            .iter()
            .all(|(m, _, _)| m.coin > Decimal::ZERO)
    );
    floor_holds("gas_coin");
}

/// Сорванные «цена ушла» (ESIM 17.11 и другие): граница по порогу шире прежней хотя бы у части.
#[test]
#[ignore = "нет записи"]
fn refused_purchases_get_a_wider_bound() {
    let all = cases("refused");
    assert!(all.iter().any(|(m, _, _)| m.bound > m.avg * d("1.005")));
}

/// Пары покупок одного кошелька: список {"ticker", "plan"} второй сделки — её списание вычитается из свободного.
#[test]
#[ignore = "нет записи"]
fn overlapping_purchases_are_counted() {
    for v in read("buy_bound_591/overlap.json").as_array().unwrap() {
        let c = calc(&v["plan"], v["ticker"].as_str().unwrap());
        let deal = Deal::new("x".into(), c.direction, v["plan"].clone(), c.profit_usd);
        assert!(spend_of(&deal, d("5")) >= dec(&v["plan"]["spend_max"]));
    }
}
