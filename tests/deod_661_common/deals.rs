//! Файл: tests/deod_661_common/deals.rs
//! Что делает: сделки стенда решения 661 (суммы заданы тестом) — свежая, с проданной частью, хвост DEOD; стенд с остатком
//! и двумя оценёнными площадками; прогон режима застрявшей монеты.
//! Кто вызывает: tests/sell_split_*_661.rs.
use arb::core::deal::{Deal, Step};
use arb::core::stuck_reason::StuckReason;
use arb::core::types::*;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use super::{Q, Stand, asset, d, level, stand, v};

/// Сделка bsc_dex → bingx: `qty` монет на bingx, куплено столько же за `invested`.
pub fn deal(id: &str, qty: &str, invested: &str) -> Deal {
    let dir = Direction { asset: asset(), buy_on: v("bsc_dex"), sell_on: v("bingx"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    let mut x = Deal::new(id.into(), dir, json!(null), Decimal::ZERO);
    x.at = v("bingx");
    x.qty = d(qty);
    x.invested = d(invested);
    x.spent = d("18");
    x.step = Step::Selling;
    x.dex_account = Some(DexAccountId("w".into()));
    x.buy = Some(result("bsc_dex", Side::Buy, d(qty), d(invested) / d(qty)));
    x
}

/// Остаток: у сделки уже была продажа `sold` монет за `proceeds`, осталось `left`.
pub fn rest(id: &str, left: &str, sold: &str, proceeds: &str) -> Deal {
    let mut x = deal(id, Q, "960");
    x.sells.push(result("bingx", Side::Sell, d(sold), d(proceeds) / d(sold)));
    x.proceeds = d(proceeds);
    x.qty = d(left);
    x
}

fn result(venue: &str, side: Side, qty: Decimal, avg: Decimal) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: v(venue),
            asset: asset(),
            side,
            qty,
            worst_price: arb::core::types::OwnPx::for_test(avg),
            deal_id: String::new(),
            route: None,
            exit_position: side == Side::Sell,
            remeasure: None,
            cash: arb::core::types::Cash::Base,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: qty,
        avg_price: avg,
        fees: vec![],
        venue_ref: "стенд".into(),
        chain: None,
        finished_at: Utc::now(),
        executor: None,
    }
}

pub const REST: &str = "661-REST";
pub const LEFT: &str = "31345.47";

/// Хвост DEOD: верх продан за 1 081,22, сделка в плюсе, осталось 31 345,47 (себестоимость 264,98).
pub fn tail() -> Deal {
    rest(REST, LEFT, "82216.39", "1081.22")
}

/// Стенд с остатком: стакан bingx — одна цена `here`; единицы подтверждены, цель bsc_dex оценена по `there` (σ есть).
pub async fn both(name: &str, here: &str, there: &str) -> Stand {
    let s = stand(name, level(here, "500000")).await;
    s.units_known();
    s.sigma("bsc_dex").await;
    *s.dex.0.bids.lock().unwrap() = level(there, "1000000");
    *s.bingx.0.coin.lock().unwrap() = d(LEFT);
    s
}

pub async fn run(s: &Stand, x: Deal) -> Vec<String> {
    arb::core::ledger::save(&s.core, &x).await;
    arb::core::stuck::handle_as_is(&s.core, x, StuckReason::Partial(d(LEFT))).await;
    s.lines(REST)
}

/// Ордеров здесь нет, решает человек; строка остатка в алерте.
pub fn waits(s: &Stand, t: &[String]) {
    assert!(s.orders().is_empty(), "{t:#?}");
    assert_eq!(s.saved(REST).step, Step::WaitingHuman, "{t:#?}");
}
