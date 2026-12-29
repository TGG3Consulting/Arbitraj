//! Файл: tests/deep_751_common/deals.rs
//! Что делает: сделки стенда решения 751 (суммы заданы тестом) — монеты лежат на xt, с записью покупки и без.
//! Кто вызывает: tests/deep_book_751.rs, tests/deep_order_751.rs.
use arb::core::deal::{Deal, Step};
use arb::core::types::*;
use rust_decimal::Decimal;
use serde_json::json;

use super::{d, wkc, xt};

/// Запись покупки сделки: с ней порог остатка после частичной продажи считается от его себестоимости (решение 661).
pub fn bought(mut x: Deal) -> Deal {
    let avg = x.invested / x.qty;
    x.buy = Some(TradeResult {
        request: TradeRequest {
            venue: x.direction.buy_on.clone(),
            asset: wkc(),
            side: Side::Buy,
            qty: x.qty,
            worst_price: arb::core::types::OwnPx::for_test(avg),
            deal_id: x.id.clone(),
            route: None,
            exit_position: false,
            remeasure: None,
            cash: arb::core::types::Cash::Base,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: x.qty,
        avg_price: avg,
        fees: vec![],
        venue_ref: "стенд".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    });
    x
}

/// Сделка bsc_dex → xt: `qty` монет лежат на xt, вложено `invested`.
pub fn deal(id: &str, qty: &str, invested: &str) -> Deal {
    let dir = Direction { asset: wkc(), buy_on: VenueId("bsc_dex".into()), sell_on: xt(), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    let mut x = Deal::new(id.into(), dir, json!(null), Decimal::ZERO);
    x.at = xt();
    x.qty = d(qty);
    x.invested = d(invested);
    x.step = Step::Selling;
    x
}
