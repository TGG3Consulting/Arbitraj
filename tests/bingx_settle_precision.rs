//! Файл: tests/bingx_settle_precision.rs
//! Что делает: живой дефект 30.11.2026, сделка 20261130124614370TOSHI (base_dex → bingx, нога Fund): конверсия на
//! BingX — покупка USDC за USDT, IOC, USDC-USDT, запрос 268.580 по 1.0011 (предел этапа 268.875438 = 268.58 × 1.0011).
//! Ответ BingX (запись шага settlement-intents): status FILLED, executedQty 268.58, cummulativeQuoteQty
//! "268.87543800000003" (шум float биржи), комиссий нет. Ядро сочло дебет > предела — исполненная конверсия встала.
//! Проверяется общее правило gateway/pair_amount.rs: адаптер BingX отдаёт сумму в точности пары (tickSize × stepSize
//! справочника), сверка сохранённого ордера (settle.rs same_order) принимает этот ответ.
//! Данные: справочник пар — живой ответ BingX tests/data/bingx_2026-11-21/symbols.json (USDC-USDT: tickSize 1e-05,
//! stepSize 0.001). Записанного окончательного ответа «Query Order details» USDC-USDT в tests/data нет — форма ответа
//! по docs-v3 Spot → Trades Endpoints → «Query Order details» (поля symbol, orderId, price, origQty, executedQty,
//! cummulativeQuoteQty, status, type, side, clientOrderID), значения — факты сделки TOSHI; orderId и clientOrderID —
//! любые (в записи шага их нет в постановке задачи), поля fee/feeAsset не заданы (у сделки fees []).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bingx (ctx, order_state, settle, symbols), arb::gateway (pair_amount,
//! settlement_intent, pending), arb::settings, arb::storage, arb::secrets.

use arb::core::types::{Asset, Side, TradeRequest, TradeStatus, VenueId};
use arb::gateway::pending::PendingRef;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bingx::symbols::{Symbols, parse_list};
use arb::venues::bingx::{ctx::Ctx, order_state, settle};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::str::FromStr;
use tokio::sync::broadcast;

const ID: &str = "1735963671248581120";
const CLIENT: &str = "toshi_fund_buy";

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Окружение адаптера BingX на временной SQLite (сеть не нужна: result только разбирает ответ).
async fn ctx(name: &str) -> Ctx {
    let dir =
        std::env::temp_dir().join(format!("arb-bingx-precision-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = arb::settings::store::Store::load(db, changes, journal.clone())
        .await
        .unwrap();
    Ctx {
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
        raw: RawLog::start(dir.join("raw"), settings),
        taps: Default::default(),
    }
}

/// Справочник пар из живого ответа BingX 21.11.2026.
fn symbols() -> Symbols {
    let v: Value =
        serde_json::from_str(include_str!("data/bingx_2026-11-21/symbols.json")).unwrap();
    let map = parse_list(&v["data"], "USDT").unwrap();
    let s = Symbols::default();
    s.load(map, chrono::Utc::now());
    s
}

/// Ответ «Query Order details» (data) формы docs-v3 со значениями сделки TOSHI.
fn answer() -> Value {
    json!({
        "symbol": "USDC-USDT", "orderId": ID, "price": "1.0011", "origQty": "268.58",
        "executedQty": "268.58", "cummulativeQuoteQty": "268.87543800000003",
        "status": "FILLED", "type": "LIMIT", "side": "BUY", "clientOrderID": CLIENT
    })
}

fn request() -> TradeRequest {
    TradeRequest {
        venue: VenueId("bingx".into()),
        asset: Asset {
            chain: None,
            ticker: "USDC".into(),
            contract: None,
        },
        side: Side::Buy,
        qty: d("268.580"),
        worst_price: arb::core::types::OwnPx::for_test(d("1.0011")),
        deal_id: "20261130124614370TOSHI".into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

#[tokio::test]
async fn toshi_fund_buy_gross_in_pair_precision() {
    let ctx = ctx("toshi").await;
    let unit = symbols().quote_unit("USDC-USDT");
    assert_eq!(
        unit,
        Some(d("0.00000001")),
        "tickSize 1e-05 × stepSize 0.001"
    );
    let s = answer();
    // Сверка сохранённого ордера по своему ID принимает этот ответ (символ, ID, сторона, количество).
    let p = PendingRef::order("USDC-USDT", CLIENT, d("268.580"), &arb::core::types::Cash::Base).with_ref(ID);
    assert_eq!(settle::same_order(&s, &p, Side::Buy).as_deref(), Some(ID));
    let fill = arb::gateway::settlement_intent::capture(async {
        order_state::result(&ctx, request(), &s, ID.into(), unit)
    })
    .await
    .unwrap();
    // Было: gross_quote 268.87543800000003 > предела 268.875438. Стало: ровно 268.58 × 1.0011.
    assert_eq!(fill.gross_quote, d("268.875438"));
    assert!(fill.gross_quote <= d("268.58") * d("1.0011"));
    assert_eq!(fill.trade.avg_price, d("1.0011"));
    assert_eq!(fill.trade.filled_qty, d("268.58"));
    assert_eq!(fill.trade.status, TradeStatus::Filled);
    assert!(fill.trade.fees.is_empty());
}

/// Без единицы пары (пары нет в справочнике) — сумма как ответил BingX, с шумом (прежнее поведение).
#[tokio::test]
async fn without_pair_unit_sum_is_as_answered() {
    let ctx = ctx("raw").await;
    let fill = arb::gateway::settlement_intent::capture(async {
        order_state::result(&ctx, request(), &answer(), ID.into(), None)
    })
    .await
    .unwrap();
    assert_eq!(fill.gross_quote, d("268.87543800000003"));
}
