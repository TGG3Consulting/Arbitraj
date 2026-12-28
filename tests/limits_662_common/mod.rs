//! Файл: tests/limits_662_common/mod.rs
//! Что делает: общее для тестов решения 662 — запрос продажи, живое ядро с одной биржей (настоящий адаптер ходит в
//! локальный сервер tests/common/lost_reply_619.rs), сделка с монетами на бирже, поток с большим стеком и ответы Binance,
//! СОСТАВЛЕННЫЕ ПО ФОРМАТУ её документации (rest-api.md, enums.md, filters.md): записей этих ответов в репозитории нет.
//! Кто вызывает: tests/limits_662.rs, tests/limits_binance_662.rs, tests/limits_*_662.rs.
//! От чего зависит: arb::core, arb::gateway, tests/common/lost_reply_619.rs. allow(dead_code): каждому тесту нужна своя часть.

#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::deps::Deps;
use arb::core::types::{Asset, Direction, Side, TradeRequest, VenueId};
use arb::gateway::contract::Venue;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::lost::Env;

/// Символ пары Binance в тестах.
pub const FAR: &str = "FARUSDT";

/// Число из текста.
pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Монета по тикеру.
pub fn coin(ticker: &str) -> Asset {
    Asset { chain: None, ticker: ticker.into(), contract: None }
}

/// Запрос ордера ядра.
pub fn req(venue: &str, ticker: &str, side: Side, qty: &str, worst: &str) -> TradeRequest {
    TradeRequest {
        venue: VenueId(venue.into()),
        asset: coin(ticker),
        side,
        qty: d(qty),
        worst_price: arb::core::types::OwnPx::for_test(d(worst)),
        deal_id: "d662".into(),
        route: None,
        exit_position: side == Side::Sell,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Подписка на монету: ставки комиссии читаются фоном, WebSocket никуда не подключается. Возвращает, когда ставка пары есть.
pub async fn with_fees(v: &Arc<dyn Venue>, ticker: &str) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    v.subscribe_market(vec![arb::core::types::Pair::for_test(&coin(ticker), arb::core::types::Cash::Base)], vec![], tx).await.unwrap();
    for _ in 0..500 {
        if v.rest_book_prerequisite(&arb::core::types::Pair::for_test(&coin(ticker), arb::core::types::Cash::Base)).is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("ставка комиссии {ticker} не получена");
}

/// Ядро с одной биржей на базе и журнале окружения.
pub async fn core(e: &Env, v: Arc<dyn Venue>) -> Core {
    let gw = Registry::new();
    gw.register(v).await;
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: e.settings.clone(),
        vault: e.vault.clone(),
        journal: e.journal.clone(),
    };
    Core::start(Deps {
        gw,
        settings: e.settings.clone(),
        journal: e.journal.clone(),
        notifier,
        db: e.db.clone(),
        changes: e.changes.clone(),
        buffer: 64,
        data_dir: e.dir.clone(),
    })
    .await
}

/// Сделка: qty монет лежат на бирже venue, вложено invested.
pub fn deal(id: &str, venue: &str, ticker: &str, qty: &str, invested: &str) -> Deal {
    let dir = Direction { asset: coin(ticker), buy_on: VenueId("bsc_dex".into()), sell_on: VenueId(venue.into()), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    let mut deal = Deal::new(id.into(), dir, json!(null), Decimal::ZERO);
    deal.at = VenueId(venue.into());
    deal.qty = d(qty);
    deal.invested = d(invested);
    deal.step = Step::Selling;
    deal
}

/// Сделка в ядре после продажи и её хронология одним текстом.
pub fn saved(core: &Core, id: &str) -> (Deal, String) {
    let x = core.deals().into_iter().find(|d| d.id == id).unwrap();
    let t = x.timeline.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>().join("\n");
    (x, t)
}

/// Тело теста в потоке со стеком 16 МиБ: путь продажи с настоящим адаптером в отладочной сборке не помещается в 2 МиБ
/// (замер — tests/core_market_sell_268.rs, STACK).
pub fn big<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let run = move || {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(body);
    };
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(run).unwrap().join().unwrap();
}

/// Настройки площадки Binance сверх общих.
pub fn binance_settings() -> Vec<(&'static str, Value)> {
    vec![
        ("venue.recv_window_ms", json!(5000)),
        ("venue.my_trades_limit", json!(1000)),
        ("venue.order_time_in_force", json!("IOC")),
        ("venue.fee_deduction", json!("coin")),
        ("venue.fee_cache_s", json!(3600)),
        ("venue.fee_requests_per_sec", json!(10)),
        ("feed.stale_after_ms", json!(30000)),
        ("venue.book_stale_ms", json!(5000)),
        ("venue.ws_url", json!("ws://127.0.0.1:9")),
        ("venue.depth_levels", json!(20)),
        ("venue.book_interval", json!("100ms")),
        ("venue.ws_subs_per_sec", json!(2)),
        ("venue.ws_streams_per_msg", json!(50)),
        ("venue.ws_symbols_per_conn", json!(200)),
        ("venue.ws_silence_ms", json!(30000)),
        ("venue.ws_reconnect_pause_ms", json!(60000)),
    ]
}

/// Пара FAR/USDT ответа exchangeInfo (составлено по формату: general-endpoints, filters.md); extra — ещё фильтры.
pub fn far_info(extra: Vec<Value>) -> Value {
    let mut filters = vec![
        json!({"filterType": "PRICE_FILTER", "minPrice": "0.00001", "maxPrice": "1000", "tickSize": "0.00001"}),
        json!({"filterType": "LOT_SIZE", "minQty": "1", "maxQty": "900000", "stepSize": "1"}),
        json!({"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": true, "maxNotional": "9000000",
               "applyMaxToMarket": false, "avgPriceMins": 5}),
    ];
    filters.extend(extra);
    json!({"symbols": [{
        "symbol": FAR, "status": "TRADING", "baseAsset": "FAR", "quoteAsset": "USDT",
        "orderTypes": ["LIMIT", "MARKET"], "isSpotTradingAllowed": true, "permissionSets": [["SPOT"]], "filters": filters
    }]})
}

/// Ответ FULL на ордер продажи FAR (rest-api «Trading endpoints», enums.md «Expiry Reasons»; составлено по формату).
pub fn far_order(kind: &str, qty: &str, filled: &str, why: &str) -> Value {
    let quote = (d(filled) * d("0.5")).to_string();
    let fills = if d(filled).is_zero() {
        json!([])
    } else {
        json!([{"price": "0.5", "qty": filled, "commission": "0.1", "commissionAsset": "USDT"}])
    };
    json!({"symbol": FAR, "orderId": 77, "clientOrderId": "s1", "price": "0.0", "origQty": qty, "executedQty": filled,
           "cummulativeQuoteQty": quote, "status": "EXPIRED", "timeInForce": "IOC", "type": kind, "side": "SELL",
           "expiryReason": why, "fills": fills})
}

/// Сервер Binance: справочник, счёт с FAR, ставки, стакан (покупатели 0.50 и 0.49; составлено по формату).
pub fn binance_routes(e: &Env, info: Value, free: &str) {
    e.srv.on("GET /api/v3/exchangeInfo", Some((200, info)));
    e.srv.on(
        "GET /api/v3/account?",
        Some((200, json!({"permissions": ["SPOT"], "balances": [{"asset": "FAR", "free": free, "locked": "0"}]}))),
    );
    e.srv.on(
        "GET /api/v3/account/commission?",
        Some((200, json!({"symbol": FAR, "standardCommission": {"maker": "0.001", "taker": "0.001", "buyer": "0", "seller": "0"}}))),
    );
    e.srv.on(
        "GET /api/v3/depth?",
        Some((200, json!({"lastUpdateId": 1, "bids": [["0.50", "600"], ["0.49", "9000"]], "asks": [["0.51", "9000"]]}))),
    );
}
