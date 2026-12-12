//! Файл: tests/notify_day_total.rs
//! Что делает: решение 520 — «Итог дня» Telegram (notify/day_total.rs) на записанной сделке DOS
//! (tests/data/restart_filled_2026-12-04/deal_DOS.json, два начисления «факт» 04.12.2026 22:41:15 и 22:42:04 UTC):
//! сумма окна 00:00 UTC → нажатие равна сумме начислений Deal.day_book до момента нажатия; другой день — ноль.
//! Кто вызывает: cargo test. От чего зависит: arb::notify::day_total, arb::core::deal::Deal.

use arb::core::deal::Deal;
use arb::notify::day_total::{text, total};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use std::str::FromStr;

/// Сделка из записи; поля plan_profit_usd в записи нет — ставится нулём (тест на него не опирается).
fn deal() -> Deal {
    let raw =
        std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["plan_profit_usd"] = serde_json::json!("0");
    serde_json::from_value(v).unwrap()
}

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

#[test]
fn window_sum_matches_day_book() {
    let d = vec![deal()];
    let a = Decimal::from_str("0.64732905166087389479999989").unwrap();
    let b = Decimal::from_str("-0.00160181520300000099999994").unwrap();
    // Между двумя начислениями — только первое.
    let t = total(&d, at("2026-12-04T22:41:30Z"));
    assert_eq!((t.total_usd, t.fact_usd, t.deals, t.plus), (a, a, 1, 1));
    // После обоих — сумма записанных начислений, оценки нет.
    let t = total(&d, at("2026-12-04T23:59:00Z"));
    assert_eq!(t.total_usd, a + b);
    assert_eq!(t.estimate_usd, Decimal::ZERO);
    assert_eq!((t.deals, t.plus, t.minus), (1, 1, 0));
    // Сумма = все начисления сделки за 04.12 (как итог дня бота, core/deal_book.rs).
    let all: Decimal = d[0].day_book.iter().map(|e| e.amount).sum();
    assert_eq!(t.total_usd, all);
    // Следующий день UTC — окна нет.
    let t = total(&d, at("2026-12-05T10:00:00Z"));
    assert_eq!((t.total_usd, t.deals), (Decimal::ZERO, 0));
    assert!(text(&d, at("2026-12-04T23:59:00Z")).contains("Сделок: 1 (в плюсе 1, в минусе 0)"));
}
