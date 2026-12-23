//! Файл: tests/buy_bound_bnb_591.rs
//! Что делает: решение 591 — затраты в монете сделки (K > 0): монета сделки BNB, газ платится ею же. Это СОБРАННЫЙ ПЛАН, а
//! НЕ СДЕЛКА БОТА: вход обмена USDT → WBNB, газ, цена газа и открытый стакан BingX — запись
//! tests/data/buy_bound_591/bnb.json; объём 1 BNB, комиссия 0.1 %, газ перевода 21000 — условные. Разницы цен в записи нет,
//! прибыль отрицательная, поэтому порог тоже условный — на 1 USDT ниже прибыли плана (процент −50 не связывает).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::buy_bound, arb::gateway::frozen (walk), tests/buy_bound_common. Моков нет.

mod buy_bound_common;

use rust_decimal::Decimal;
use serde_json::json;

use arb::core::buy_bound::{bound, full_profit, model};
use arb::core::types::PriceLevel;
use arb::gateway::frozen::walk;

use buy_bound_common::{calc, d, dec, read};

#[test]
fn gas_paid_in_the_bought_coin_lowers_the_bound_and_keeps_the_floor() {
    let r = read("buy_bound_591/bnb.json");
    let wei = |k: &str| dec(&r[k]) / d("1000000000000000000");
    let bids: Vec<PriceLevel> = r["book"]["data"]["bids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| PriceLevel {
            price: dec(&b[0]),
            qty: dec(&b[1]),
        })
        .collect();
    let step = dec(&r["symbol"]["data"]["symbols"][0]["stepSize"]);
    let (qty, invested, price) = (wei("qty_wei"), wei("paid_wei"), wei("gas_price_wei"));
    let (sold, proceeds) = walk(&bids, qty);
    assert_eq!(sold, qty, "глубины записи хватает");
    let (swap, transfer) = (dec(&r["gas_used"]) * price, d("21000") * price);
    let fee = proceeds * d("0.001");
    let costs = (swap + transfer) * invested / qty + fee;
    let row = |kind: &str, stage: &str, amount: Decimal, asset: &str| {
        json!({"kind": kind, "stage": stage, "amount": amount.to_string(), "asset": asset,
               "usdt": null, "in_price": false, "in_qty": false})
    };
    let plan = json!({
        "qty": qty.to_string(), "invested": invested.to_string(), "proceeds": proceeds.to_string(),
        "costs_usdt": costs.to_string(), "profit_usd": (proceeds - invested - costs).to_string(),
        "costs": [row("Gas", "A", swap, "BNB"), row("TransferGas", "перевод", transfer, "BNB"),
                  row("TradeFee", "B", fee, "USDT")],
    });
    let floor = proceeds - invested - costs - Decimal::ONE;
    let m = model(&calc(&plan, "BNB"), step, (floor, d("-50"))).unwrap();
    assert_eq!(m.coin, swap + transfer);
    let m = bound(m, d("20"), d("1000")).unwrap();
    assert!(m.bound > m.avg && full_profit(&m, m.bound).unwrap() >= floor);
    assert!(full_profit(&m, m.bound + d("0.000000000001")).unwrap() < floor);
    // Те же затраты, посчитанные постоянными в USDT, завысили бы границу.
    let mut flat = m;
    (flat.fixed, flat.coin) = (m.fixed + m.coin * m.avg, Decimal::ZERO);
    assert!(bound(flat, d("20"), d("1000")).unwrap().bound > m.bound);
    // Прибыль по записанному стакану: газ — по фактической цене покупки на каждом минимуме.
    for i in 0..50 {
        let paid = m.qty * (m.avg + (m.bound - m.avg) * Decimal::from(i) / Decimal::from(50));
        let got = m.least(paid).unwrap();
        assert!(got <= m.qty);
        let (_, gross) = walk(&bids, (got / step).floor() * step);
        let profit = gross - paid - fee - m.coin * paid / got;
        assert!(
            profit >= floor - d("0.000000000001"),
            "{i}: {profit} < {floor}"
        );
    }
}
