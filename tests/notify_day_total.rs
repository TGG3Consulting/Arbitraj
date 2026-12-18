//! Файл: tests/notify_day_total.rs
//! Что делает: решение 520 — «Итог дня» Telegram (notify/day_total.rs) на записанной сделке DOS
//! (tests/data/restart_filled_2026-12-04/deal_DOS.json, два начисления «факт» 04.12.2026 22:41:15 и 22:42:04 UTC):
//! сумма окна 00:00 UTC → нажатие равна сумме начислений Deal.day_book до момента нажатия; другой день — ноль.
//! Перенос 520 в линию 1218 (notify/day_total_net.rs): новая база — по сетям на той же записи: сделка DOS как сделка
//! сети BSC (USDT) и её копия как сделка Base (USDC) — две строки, каждая в валюте своей сети, итоги не складываются;
//! сделка, чья сеть не определилась, — отдельной строкой «сеть не определена», не в чужой сети (план, Н12). Сеть сделки
//! здесь задаёт тест (в боте — сеть пары направления, core/day_pair.rs of_direction): проверено только тестами,
//! теоретически.
//! Кто вызывает: cargo test. От чего зависит: arb::notify::{day_total, day_total_net}, arb::core::deal::Deal.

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

/// Копия записанной сделки DOS с другим id (сделка другой сети в тесте). Ошибок нет.
fn copy(id: &str) -> Deal {
    let mut d = deal();
    d.id = id.into();
    d
}

#[test]
fn nets_are_separate_lines_in_own_currency() {
    use arb::notify::day_total_net::{NO_NET, by_net, nets_text};
    let now = at("2026-12-04T23:59:00Z");
    let one = total(&[deal()], now);
    let d = vec![deal(), copy("base-1"), copy("lost-1")];
    let net = |x: &Deal| match x.id.as_str() {
        "lost-1" => None,
        "base-1" => Some("base".to_string()),
        _ => Some("bsc".to_string()),
    };
    let nets = by_net(&d, now, net);
    assert_eq!(nets.len(), 3);
    // Каждая сеть — итог только своих сделок (равен итогу одной записанной сделки), не сумма сетей.
    for n in [Some("bsc".to_string()), Some("base".to_string()), None] {
        assert_eq!(nets[&n], one, "{n:?}");
    }
    let unit = |c: &str| if c == "base" { "USDC".to_string() } else { "USDT".to_string() };
    let t = nets_text(&nets, now, unit);
    let sum = one.total_usd.normalize();
    assert!(t.contains("по сетям"), "{t}");
    assert!(t.contains(&format!("\nСеть bsc: {sum} USDT (факт")), "{t}");
    assert!(t.contains(&format!("\nСеть base: {sum} USDC (факт")), "{t}");
    assert!(t.ends_with(&format!("\n{NO_NET}: {sum} (факт {sum}, оценка позиций 0); сделок 1 (в плюсе 1, в минусе 0)")), "{t}");
    // Другой день UTC — сделок в окне нет, сеть не спрашивается.
    let empty = by_net(&d, at("2026-12-05T10:00:00Z"), |_| panic!("сеть не нужна"));
    assert!(empty.is_empty());
    assert!(nets_text(&empty, at("2026-12-05T10:00:00Z"), unit).ends_with("\nСделок: 0"));
}
