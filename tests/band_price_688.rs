//! Файл: tests/band_price_688.rs
//! Что проверяет: решение 688 — цена следующего ордера (venues/band_price.rs). Стаканы DEOD — ЗАПИСЬ BingX 23.12.2026
//! (tests/data/deod_2026-12-23, кадры 7, 66, 76), стакан и отказ HTX 4STOCK — записи разного времени (tests/data/sell_band_521).
//! Случайные стаканы и правила пары — проверка механизма.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::band_price, arb::core::sell_band_walk.

use arb::core::sell_band_walk::walk;
use arb::core::types::PriceLevel;
use arb::venues::band_price::{Pair, is_ioc, next, tick_up};
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::Value;

const Q: &str = "113561.86";

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn level(price: &str, qty: &str) -> PriceLevel {
    PriceLevel { price: d(price), qty: d(qty) }
}

/// Пара: шаги и минимум суммы.
fn pair(tick: &str, step: &str, min: &str) -> Pair {
    let min = d(min);
    Pair { ioc: true, up: tick_up(d(tick)), step: d(step), ok: Box::new(move |q, p| q * p >= min) }
}

fn deod(i: u64) -> Vec<PriceLevel> {
    let text = std::fs::read_to_string("tests/data/deod_2026-12-23/bingx_bids.jsonl").unwrap();
    let all = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
    let x = all.into_iter().find(|x| x["i"] == i).unwrap();
    let rows = x["bids"].as_array().unwrap().iter();
    rows.map(|r| level(r[0].as_str().unwrap(), r[1].as_str().unwrap())).collect()
}

/// Предел из отказа BingX 0,003025: продано бы всё, что дороже него.
#[test]
fn the_named_limit_sells_everything_above_it() {
    let p = pair("0.000001", "0.01", "1");
    for (i, sold) in [(7, "113485.35"), (66, "82216.39"), (76, "50031.85")] {
        let (book, mut half) = (deod(i), d(Q));
        let price = next(&p, Some(&book), d("0.000126"), Some(d("0.003025")), &mut half, d(Q)).unwrap();
        assert_eq!((price, half), (d("0.003025"), d(Q)), "кадр {i}: объём не делится");
        assert_eq!(walk(&book, d(Q), Some(price)).filled, d(sold), "кадр {i}");
    }
}

/// Числа нет: первая цена выше отклонённой для половины, четверти; ордер всё равно на всё количество — берётся целый уровень.
#[test]
fn without_a_number_the_book_names_the_price() {
    let p = pair("0.000001", "0.01", "1");
    for (i, want, half, sold) in [
        (7, "0.014101", "56780.93", "69170.05"),
        (66, "0.0122", "56780.93", "82216.39"),
        (76, "0.0122", "28390.46", "50031.85"),
    ] {
        let (book, mut h) = (deod(i), d(Q));
        let price = next(&p, Some(&book), d("0.000126"), None, &mut h, d(Q)).unwrap();
        assert_eq!((price, h), (d(want), d(half)), "кадр {i}");
        assert_eq!(walk(&book, d(Q), Some(price)).filled, d(sold), "кадр {i}");
    }
}

/// HTX 4STOCK: лучший покупатель 0,000979 ниже предела 0,00116 — ордера нет. Стакан и отказ записаны в разное время.
#[test]
fn htx_4stock_has_no_buyer_at_the_limit() {
    let v: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/sell_band_521/htx_depth_4stock.json").unwrap()).unwrap();
    let bids = find_bids(&v).expect("покупатели в записи");
    let book: Vec<_> = bids.iter().map(|r| level(&r[0].to_string(), &r[1].to_string())).collect();
    assert_eq!(book[0].price, d("0.000979"));
    let mut half = d("100000");
    let r = next(&pair("0.000001", "0.01", "1"), Some(&book), d("0.0009"), Some(d("0.00116")), &mut half, d("100000"));
    assert_eq!(r, Err("покупателей у предела нет"));
}

fn find_bids(v: &Value) -> Option<Vec<Value>> {
    match v {
        Value::Object(m) => m.get("bids").and_then(Value::as_array).cloned().or_else(|| m.values().find_map(find_bids)),
        Value::Array(a) => a.iter().find_map(find_bids),
        _ => None,
    }
}

/// Свежего стакана нет: с известным пределом цена есть, без него — нет.
#[test]
fn a_stale_book_needs_the_number() {
    let (p, mut half) = (pair("0.01", "1", "1"), d("100"));
    assert_eq!(next(&p, None, d("1"), Some(d("1.803")), &mut half, d("100")), Ok(d("1.81")), "вверх до шага");
    assert!(next(&p, None, d("1"), None, &mut half, d("100")).is_err());
    assert!(next(&p, None, d("1.8"), Some(d("1.8")), &mut half, d("100")).is_err(), "тот же предел второй раз — нужен стакан");
    assert!(next(&p, None, d("1.8"), Some(d("1.5")), &mut half, d("100")).is_err(), "предел ниже отклонённой");
}

/// У предела покупают меньше минимума пары — ордера нет; ровно минимум — есть.
#[test]
fn a_crumb_is_not_sold() {
    let p = pair("0.01", "0.1", "5");
    for (top, ok) in [("2.4", false), ("2.5", true)] {
        let book = [level("2", top), level("0.5", "1000")];
        let mut half = d("100");
        let r = next(&p, Some(&book), d("0.5"), Some(d("1.8")), &mut half, d("100"));
        assert_eq!(r.is_ok(), ok, "{top}: {r:?}");
        let r = next(&p, Some(&book), d("0.5"), None, &mut half, d("100"));
        assert_eq!(r.is_ok(), ok, "по стакану, {top}: {r:?}");
    }
}

#[test]
fn only_ioc_is_tuned() {
    assert!(["IOC", "ioc", "ImmediateOrCancel", "IMMEDIATE_OR_CANCEL"].iter().all(|t| is_ioc(t)));
    assert!(!["FOK", "fok", "FillOrKill", "FILL_OR_KILL", "GTC", "LIMIT", ""].iter().any(|t| is_ioc(t)));
}

/// Свойство на 20 000 случайных стаканов: цена строго растёт и кратна шагу, половина не растёт, продано не больше запроса и не
/// дешевле цены, подбор конечен.
#[test]
fn the_price_only_grows() {
    let mut seed = 688u64;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let mut found = 0;
    for case in 0..20_000 {
        let tick = Decimal::new(1, rnd(6) as u32);
        let step = Decimal::new(1, rnd(4) as u32);
        let mut top = Decimal::from(rnd(500) + 50) * tick;
        let mut book = vec![];
        for _ in 0..rnd(8) {
            book.push(PriceLevel { price: top, qty: Decimal::from(rnd(300)) * step });
            top -= Decimal::from(rnd(20) + 1) * tick;
            if top <= Decimal::ZERO {
                break;
            }
        }
        let p = Pair { ioc: true, up: tick_up(tick), step, ok: Box::new(|q, p| q * p > Decimal::ZERO) };
        let qty = Decimal::from(rnd(900) + 1) * step;
        let mut refused = Decimal::from(rnd(500) + 1) * tick;
        let (mut half, mut n) = (qty, 0);
        loop {
            let floor = (rnd(3) == 0).then(|| Decimal::from(rnd(6000)) * tick / Decimal::TEN);
            let was = half;
            let Ok(price) = next(&p, Some(&book), refused, floor, &mut half, qty) else { break };
            assert!(price > refused, "{case}: {price} {refused}");
            assert_eq!(price % tick, Decimal::ZERO, "{case}");
            assert!(half <= was, "{case}");
            let w = walk(&book, qty, Some(price));
            assert!(w.filled > Decimal::ZERO && w.filled <= qty && w.worst.unwrap() >= price, "{case}");
            (refused, n, found) = (price, n + 1, found + 1);
            assert!(n < 1000, "{case}: подбор не кончается");
        }
    }
    assert!(found > 1000, "проверено цен: {found}");
}

/// Округление вверх — то же, что у ордеров бирж (AwayFromZero до шага).
#[test]
fn rounding_is_the_order_rounding() {
    for (v, tick, want) in [("1.8001", "0.001", "1.801"), ("1.8", "0.001", "1.8"), ("0.003025", "0.001", "0.004"), ("1.23", "0", "1.23")] {
        assert_eq!(tick_up(d(tick))(d(v)), Some(d(want)));
        let venue = arb::venues::htx::order_rules::round(d(v), d(tick), RoundingStrategy::AwayFromZero);
        assert_eq!(tick_up(d(tick))(d(v)), Some(venue));
    }
}

/// Огромное число в тексте биржи: паники нет, предел считается неизвестным — цена по стакану, а без него ордера нет.
#[test]
fn an_absurd_limit_is_ignored() {
    let p = pair("0.000001", "0.01", "1");
    let book = deod(66);
    for huge in [Decimal::MAX, Decimal::MAX / Decimal::TEN, d("1000000000000000000000000")] {
        let mut half = d(Q);
        assert!(next(&p, None, d("0.000126"), Some(huge), &mut half, d(Q)).is_err(), "{huge}");
        assert_eq!(next(&p, Some(&book), d("0.000126"), Some(huge), &mut half, d(Q)), Ok(d("0.0122")), "{huge}");
    }
}
