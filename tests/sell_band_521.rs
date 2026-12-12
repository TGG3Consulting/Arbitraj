//! Файл: tests/sell_band_521.rs
//! Что делает: решение 521 — коридор продажи по нажатию человека на ЗАПИСАННЫХ данных HTX (tests/data/sell_band_521,
//! README там): разбор slmgt / msormlt из market-symbols; граница MCRT = 0.000082 × slmgt 0.75 = 0.0000615 — ровно
//! число отказа биржи «Sell price cannot be lower than 0.0000615 USDT»; 4STOCK — по записанному стакану кнопка на 5000
//! монет упирается в границу отказа биржи 0.00116 (ордер не отправлялся бы), а рыночная по msormlt не исполняется
//! (факт 12.12: рыночные продажи 4STOCK сняты с нулём).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::htx (symbols_parse, sell_band), arb::gateway::sell_band, arb::core::sell_band_walk.
//! Моков нет.

use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::sell_band_walk::{best, walk};
use arb::core::types::PriceLevel;
use arb::gateway::sell_band::SellBand;
use arb::venues::htx::{sell_band, symbols_parse};

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn data(name: &str) -> Value {
    let p = format!("{}/tests/data/sell_band_521/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap()
}

/// Число из текста отказа HTX «Sell price cannot be lower than X USDT».
fn border(name: &str) -> Decimal {
    let v = data(name);
    let m = v["body"]["err-msg"].as_str().unwrap();
    d(m.trim_start_matches("Sell price cannot be lower than ").trim_end_matches(" USDT"))
}

fn bids(v: &Value) -> Vec<PriceLevel> {
    v["body"]["tick"]["bids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| PriceLevel {
            price: Decimal::from_scientific(&l[0].to_string()).or_else(|_| Decimal::from_str(&l[0].to_string())).unwrap(),
            qty: Decimal::from_str(&l[1].to_string()).or_else(|_| Decimal::from_scientific(&l[1].to_string())).unwrap(),
        })
        .collect()
}

#[test]
fn htx_mcrt_limit_border_matches_exchange() {
    let (map, skipped) = symbols_parse::parse_list(&data("htx_market_symbols.json")["body"]["data"], "USDT").unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    let r = &map["MCRT"];
    assert_eq!((r.slmgt, r.msormlt), (Some(d("0.75")), Some(d("0.1"))));
    let b = sell_band::band(d("0.000082"), r.slmgt, r.msormlt, "запись");
    assert_eq!(b.limit_min, Some(border("htx_sell_reject_mcrt.json")));
}

#[test]
fn htx_4stock_button_blocked_and_market_empty() {
    let (map, _) = symbols_parse::parse_list(&data("htx_market_symbols.json")["body"]["data"], "USDT").unwrap();
    let r = &map["4STOCK"];
    assert_eq!((r.slmgt, r.msormlt), (Some(d("0.9")), Some(d("0.05"))));
    let lim = border("htx_sell_reject_4stock.json");
    // Последняя сделка, при которой биржа назвала границу 0.00116: 0.00116 / slmgt.
    let last = lim / r.slmgt.unwrap();
    let b = sell_band::band(last, r.slmgt, r.msormlt, "запись");
    assert_eq!(b.limit_min.map(|x| x.round_dp(12)), Some(lim));
    let book = bids(&data("htx_depth_4stock.json"));
    let top = best(&book);
    assert_eq!(top, Some(d("0.000979")));
    // Кнопка на 5000 монет: нужен уровень 0.000969 — ниже границы: ордер не отправляется.
    let w = walk(&book, d("5000"), None);
    assert_eq!(w.need, Some(d("0.000969")));
    assert!(w.need.unwrap() < b.limit_floor(top).unwrap());
    // Рыночная: граница last × 0.95 выше лучшего bid — не исполнится ничего (кнопки «Да» нет).
    let m = walk(&book, d("5000"), b.market_floor(top));
    assert_eq!(m.filled, Decimal::ZERO);
    assert!(m.avg().is_none());
}

#[test]
fn relative_floor_and_partial_fill() {
    let book = bids(&data("htx_depth_4stock.json"));
    // Граница «от лучшего bid» (OKX рынок, KuCoin): 0.000979 × (1 − 0.05) = 0.00093005 — исполнятся только 2 уровня.
    let b = SellBand { market_below_best: Some(d("0.05")), ..SellBand::default() };
    let f = b.market_floor(best(&book)).unwrap();
    assert_eq!(f, d("0.00093005"));
    let w = walk(&book, d("10000"), Some(f));
    assert_eq!(w.filled, d("2214.144") + d("5159.9588"));
    assert_eq!(w.worst, Some(d("0.000969")));
}
