//! Файл: tests/wkc_751/mod.rs
//! Что делает: сцена WKC (запись покупателей MEXC 28.12.2026, tests/data/wkc_mexc_2026-12-28) на стенде tests/deod_661_common: монеты
//! лежат на bingx стенда, обычный стакан показывает первые строки. Количество и вложенное — круглые числа (README записи).
//! Кто вызывает: tests/deep_stream_751.rs, tests/deep_window_751.rs, tests/deep_sale_751.rs, tests/deep_stack_751.rs.
#![allow(dead_code)]
use super::deod_661_common::{self as c, Stand, d, shop::Bids};
use arb::core::deal::{Deal, Step};
use arb::core::types::PriceLevel;
use rust_decimal::Decimal;

pub const ALL: &str = "28580000000";

/// Все строки покупателей записи.
pub fn rows() -> Bids {
    use std::io::Read;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/wkc_mexc_2026-12-28/book.json.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()).read_to_string(&mut text).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let rows: Vec<(String, String)> = serde_json::from_value(v["bids"].clone()).unwrap();
    rows.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// Те же строки, цены умножены.
pub fn scaled(k: &str) -> Bids {
    rows().into_iter().map(|l| PriceLevel { price: l.price * d(k), ..l }).collect()
}

/// Те же строки, лучшая цена ниже на `n` последних знаков цены (1e-11).
pub fn nudged(n: i64) -> Bids {
    let mut b = rows();
    b[0].price -= Decimal::new(n, 11);
    b
}

/// Рынок ниже: цены стакана bingx умножаются.
pub fn cheaper(s: &Stand, k: &str) {
    s.bingx.0.bids.lock().unwrap().iter_mut().for_each(|l| l.price *= d(k));
}

/// Стенд: на bingx — вся сделка и стакан записи; обычный стакан — `top` строк, глубже — ступени `steps`.
pub async fn wkc(name: &str, top: usize, steps: &'static [u32]) -> Stand {
    let s = c::stand(&format!("751-{name}"), rows()).await;
    s.bingx.0.deep.set(top, steps);
    *s.bingx.0.coin.lock().unwrap() = d(ALL);
    s
}

pub fn wkc_deal(id: &str) -> Deal {
    c::deal(id, ALL, "1430")
}

/// Котировка продажи на bingx: (выручка чистыми, средняя).
pub async fn value(s: &Stand, qty: &str) -> Result<(Decimal, Decimal), String> {
    let got = arb::core::trade_ops::sell_value(&s.core, None, &c::v("bingx"), &c::asset(), d(qty)).await;
    got.map(|(v, q)| (v, q.avg_price))
}

/// Наша же сделка, монеты которой уже лежат на poloniex и продадутся раньше.
pub fn neighbour(s: &Stand, qty: &str) {
    let mut x = c::deal("751-N0", qty, "500");
    x.at = c::v("poloniex");
    x.step = Step::Selling;
    x.updated_at = chrono::Utc::now() + chrono::Duration::hours(1);
    let mut deals = s.core.inner.deals.lock().unwrap();
    arb::core::unsettled::track(&s.core, &x);
    deals.insert(x.id.clone(), x);
}
