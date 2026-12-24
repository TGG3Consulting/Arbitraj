//! Файл: tests/sell_split_arrive_661.rs
//! Что делает: решение 661 на живом ядре (стенд tests/deod_661_common, ПРОВЕРКА МЕХАНИЗМА: суммы и цены заданы тестом) —
//! остаток приехал на DEX (площадка покупки); раздельный возврат выручки; перезапуск между частью и остатком; монета с
//! налогом перевода и разными единицами на площадках.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, sell_split, sell_rest, cash_return_parts, trade_ops),
//! tests/deod_661_common.
mod deod_661_common;

use arb::core::cash_return_parts;
use arb::core::deal::{Deal, Step};
use arb::core::sell::sell_after_relay;
use arb::core::sell_rest::{Cost, cost};
use arb::core::sell_split::{Cut, Way, cut};
use arb::core::types::{CheckState, CoinCheck, TokenTaxes};
use arb::gateway::events::MarketEvent;
use deod_661_common::*;
use rust_decimal::Decimal;
use serde_json::json;

/// Остаток после вывода на bsc_dex: 31 345,47 − 33; себестоимость ≈ 264,70.
const CAME: &str = "31312.47";

/// Стенд, где остаток уже на bsc_dex по цене `price`, и сделка в учёте.
async fn on_dex(name: &str, price: &str) -> (Stand, Deal) {
    let s = stand(name, frame(N67)).await;
    *s.dex.0.bids.lock().unwrap() = level(price, "1000000");
    *s.dex.0.coin.lock().unwrap() = d(CAME);
    let mut x = tail();
    (x.at, x.qty, x.relays, x.step) = (v("bsc_dex"), d(CAME), 1, Step::Selling);
    arb::core::ledger::save(&s.core, &x).await;
    (s, x)
}

/// Б3 на DEX: 7,7 % ниже себестоимости — в пороге, продан, и граница пере-замера в запросе — от остатка (264,70 × 80 %);
/// вдвое ниже — человеку, хотя сделка в плюсе.
#[test]
fn rest_on_dex_uses_its_own_threshold() {
    big(async {
        let (s, x) = on_dex("dex-ok", "0.0078").await;
        sell_after_relay(&s.core, x).await;
        let t = s.lines(REST);
        let floor = {
            let sent = s.dex.0.orders.lock().unwrap();
            assert_eq!(sent.len(), 1, "{t:#?}");
            assert_eq!(sent[0].0.qty, d(CAME));
            sent[0].0.remeasure.clone().unwrap().floor
        };
        assert_eq!(floor.round_dp(1), d("211.8"), "{t:#?}");
        assert_eq!(s.saved(REST).step, Step::Closed, "{t:#?}");
        let (s, x) = on_dex("dex-low", "0.0039").await;
        sell_after_relay(&s.core, x).await;
        let t = s.lines(REST);
        assert!(s.dex.0.orders.lock().unwrap().is_empty(), "{t:#?}");
        waits(&s, &t);
    });
}

/// Верх продан на bingx, остаток — на площадке покупки: возврат один, только с bingx и только его выручка.
#[test]
fn proceeds_return_once_from_the_part_venue() {
    big(async {
        let (s, mut x) = on_dex("return", "0.0086").await;
        x.return_usdt = true;
        sell_after_relay(&s.core, x).await;
        let (y, t) = (s.saved(REST), s.lines(REST));
        assert_eq!((y.step, y.sells.len()), (Step::Closed, 2), "{t:#?}");
        let parts = cash_return_parts::all(&y);
        assert_eq!(parts.len(), 1, "{parts:?}");
        assert_eq!(parts[0].venue(), &v("bingx"), "{parts:?}");
        assert_eq!(cash_return_parts::sold_at(&y, &v("bingx")).round_dp(2), d("1081.22"));
    });
}

/// Бот перезапущен, когда часть уже в учёте, а остаток ещё нет: сделка — человеку с тем же остатком, ордеров нет.
#[test]
fn restart_between_part_and_rest_asks_the_human() {
    big(async {
        let s = stand("restart", frame(N67)).await;
        let mut x = tail();
        x.step = Step::Selling;
        arb::core::ledger::save(&s.core, &x).await;
        let s = restarted("restart", frame(N67)).await;
        let (y, t) = (s.saved(REST), s.lines(REST));
        assert_eq!((y.step, y.qty, y.sells.len()), (Step::Halted, d(LEFT), 1), "{t:#?}");
        assert!(s.orders().is_empty(), "{t:#?}");
    });
}

/// На bingx одна единица тикера — 2 токена, налог перевода 5 %: цена покупки — в единицах bingx, хвост оценён после
/// комиссии и налога.
#[test]
fn tax_and_units_enter_the_cut() {
    big(async {
        let s = stand("units", frame(N67)).await;
        s.set("venue.ticker_units", Some("bingx"), json!(["DEOD=2"])).await;
        let five = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: d("5") };
        let check = CoinCheck {
            venue: v("bsc_dex"),
            asset: asset(),
            taxes: CheckState::Known(five),
            source: "стенд".into(),
            checked_at: Some(chrono::Utc::now()),
            wait: None,
        };
        s.core.inner.market.write().unwrap().apply(MarketEvent::CoinCheck(check));
        let mut x = deal(REST, Q, "960");
        x.buy.as_mut().unwrap().filled_qty = d(Q) * Decimal::TWO;
        let e = d("960") / d(Q);
        assert_eq!(cost(&s.core, &x), Cost::Per(e));
        let quote = arb::core::trade_ops::deal_quote(&s.core, &x).await.unwrap();
        let Cut::Part(l) = cut(&s.core, &x, &quote, Way::Auto).await else {
            panic!("отреза нет")
        };
        let want = (d(LEFT) - d("33")) * d("0.95") * e * d("0.8");
        assert_eq!((l.qty, l.rest.round_dp(8)), (d("82216.39"), want.round_dp(8)));
    });
}
