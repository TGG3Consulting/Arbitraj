//! Файл: tests/multicur_adapters_770.rs
//! Что делает: решение 770 (критик П0.3, О2) — адаптер биржи, который держит одну валюту, на пару в другой отвечает отказом, а не за
//! основную пару: котировка, снимки, ордера, проверка ордера, подписка, переподписка и версия стакана. Настоящие адаптеры 14 бирж
//! ходят в локальный сервер: до биржи не доходит ни один запрос. Сторож — проверка стоит у каждого метода с парой.
//! П2.1–П2.3 — все биржи, кроме CoinEx, держат две валюты: справочник, событие пар, ставки, стаканы,
//! комиссия, ордер, надзор, делистинг — у каждой пары свои; валюта, убранная из списка, работает, пока её просит ядро. Что записано, а
//! что составлено — multicur_pairs_common. Денежные пути второй пары — multicur_orders_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, guard_770_common, multicur_pairs_common},
//! common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod guard_770_common;
mod multicur_pairs_common;

use std::sync::Arc;

use arb::core::types::{Asset, Cash, Pair, Side, TradeRequest};
use arb::gateway::contract::Venue;
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::gateway::feed_health::BookPrint;
use rust_decimal::Decimal;

use band_688_common as bench;
use guard_770_common::{check_reading, code, root};
use multicur_pairs_common::{
    BASE, MULTI, Shop, broken, coin, fee_path, listing, listing_path, named, pair, row, shop, swap, swap_row, symbol, three, topic,
};

const VENUES: [&str; 14] =
    ["binance", "bingx", "bitget", "bybit", "coinex", "gate", "htx", "kraken", "kucoin", "mexc", "okx", "phemex", "poloniex", "xt"];

/// Методы с парой, которым проверка не нужна: ордер уже отправлен и ищется по ID; учёт потока сам хранит пары; порядок мест — пары, которые
/// подписка уже приняла.
const FREE: [&str; 4] = ["resolve_trade", "inspect_settlement_order", "feed_health_for", "reorder"];

/// Методы, которых у биржи нет и у основной пары: отвечает контракт — «не применимо».
const ABSENT: [(&str, &str); 14] = [
    ("bybit", "quote_deep"),
    ("okx", "quote_deep"),
    ("gate", "book_from_rest"),
    ("bybit", "book_from_rest"),
    ("binance", "book_from_rest"),
    ("bitget", "book_from_rest"),
    ("okx", "book_from_rest"),
    ("kraken", "quote_deep"),
    ("phemex", "quote_deep"),
    ("htx", "book_from_rest"),
    ("kraken", "book_from_rest"),
    ("phemex", "book_from_rest"),
    ("poloniex", "book_from_rest"),
    ("xt", "book_from_rest"),
];

/// Адаптер биржи и её локальный сервер.
async fn adapter(v: &'static str) -> (lost::Env, Arc<dyn Venue>) {
    if v != "kraken" {
        let e = bench::env("770-foreign", v, None, None).await;
        let x = bench::venue(&e, v);
        return (e, x);
    }
    let e = lost::env("770-foreign", v, &[("kraken.api_key", "k"), ("kraken.api_secret", "c2VjcmV0")], &[]).await;
    let x = Arc::new(arb::venues::kraken::Kraken::new(ctx_619!(kraken, e, lane)));
    (e, x)
}

/// Отказ на чужую валюту: одна валюта навсегда — «не применимо»; несколько, а набора ядра ещё не было — «данных ещё нет» (критик П2.1, О1).
/// Подписка с парой вне своего набора — «не применимо» у всех.
fn refused<T>(v: &str, what: &str, r: GatewayResult<T>) {
    let e = r.err().unwrap_or_else(|| panic!("{v} {what}: ответ за чужую пару"));
    let waits = MULTI.contains(&v) && what != "subscribe_market" && !ABSENT.contains(&(v, what));
    assert_eq!(e.code, if waits { ErrorCode::StaleData } else { ErrorCode::NotApplicable }, "{v} {what}: {}", e.message);
}

async fn unknown_currency_is_refused(v: &'static str) {
    let (e, x) = adapter(v).await;
    let coin = Asset { chain: None, ticker: "CAKE".into(), contract: None };
    let usdc = Cash::Named("USDC".into());
    let on = Pair::for_test(&coin, usdc.clone());
    let order = || TradeRequest {
        venue: x.id(),
        asset: coin.clone(),
        side: Side::Sell,
        qty: Decimal::TEN,
        worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: "d770".into(),
        route: None,
        exit_position: true,
        remeasure: None,
        cash: usdc.clone(),
        client_id: None,
    };
    let quote = x.quote(&on, Side::Sell, Decimal::ONE).await.unwrap_err();
    let said = if MULTI.contains(&v) { "набор валют биржи ещё не получен (подписки не было) — пары к USDC" } else { "пар к USDC" };
    assert!(quote.message.contains(&format!("{v}: {said}")), "{}", quote.message);
    refused(v, "quote_fills", x.quote_fills(&on, Side::Sell, Decimal::ONE).await);
    refused(v, "quote_snapshot", x.quote_snapshot(&on, Side::Sell).await);
    refused(v, "quote_rest", x.quote_rest(&on, Side::Sell).await);
    refused(v, "quote_deep", x.quote_deep(&on, Side::Sell, 5000).await);
    refused(v, "trade", x.trade(order()).await);
    refused(v, "trade_market_sell", x.trade_market_sell(order()).await);
    refused(v, "check_order", x.check_order(&order()).await);
    refused(v, "prepare_order", x.prepare_order(order()).await);
    refused(v, "resubscribe_pair", x.resubscribe_pair("market-1", &on).await);
    refused(v, "book_version", x.book_version(&on).await);
    let levels = BookPrint { bids: vec![], asks: vec![] };
    refused(v, "book_from_rest", x.book_from_rest(&on, &levels, 1, 2));
    // Чужая валюта хоть у одной пары — отказ всей подписке, а не молчаливая подписка на основную.
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    refused(v, "subscribe_market", x.subscribe_market(vec![Pair::for_test(&coin, Cash::Base), on.clone()], vec![], tx).await);
    x.book_confirmed(&on, i64::MAX);
    x.book_unconfirmed(&on);
    assert_eq!(e.srv.all(""), Vec::<String>::new(), "{v}: к бирже ни одного запроса");
}

macro_rules! each {
    ($($name:ident $venue:literal),*) => {$(
        #[tokio::test]
        async fn $name() {
            Box::pin(unknown_currency_is_refused($venue)).await;
        }
    )*};
}

each!(
    unknown_currency_is_refused_binance "binance",
    unknown_currency_is_refused_bingx "bingx",
    unknown_currency_is_refused_bitget "bitget",
    unknown_currency_is_refused_bybit "bybit",
    unknown_currency_is_refused_coinex "coinex",
    unknown_currency_is_refused_gate "gate",
    unknown_currency_is_refused_htx "htx",
    unknown_currency_is_refused_kraken "kraken",
    unknown_currency_is_refused_kucoin "kucoin",
    unknown_currency_is_refused_mexc "mexc",
    unknown_currency_is_refused_okx "okx",
    unknown_currency_is_refused_phemex "phemex",
    unknown_currency_is_refused_poloniex "poloniex",
    unknown_currency_is_refused_xt "xt"
);

/// Методы контракта, принимающие пару, у которых проверки валюты нет.
fn unchecked(text: &str) -> Vec<String> {
    let lines = code(text);
    let from = lines.iter().position(|l| l.text.starts_with("impl Venue for")).expect("impl Venue");
    let block: Vec<_> = lines[from..].iter().take_while(|l| l.text != "}").collect();
    let mut out: Vec<(String, String)> = vec![];
    for l in block {
        if out.last().is_none_or(|x| x.0 != l.function) {
            out.push((l.function.clone(), String::new()));
        }
        out.last_mut().unwrap().1.push_str(&l.text);
    }
    let asks = |t: &str| {
        let head = t.split('{').next().unwrap_or_default();
        ["Pair", "TradeRequest", "LocalSellOrder"].iter().any(|k| head.contains(k))
    };
    let sure = |t: &str| ["pair_cash::only_base", "quote.sure(", "quote.take(", "cash().is_base()"].iter().any(|x| t.contains(x));
    out.into_iter().filter(|(f, t)| asks(t) && !sure(t) && !FREE.contains(&f.as_str())).map(|(f, _)| f).collect()
}

#[test]
fn every_pair_method_checks_currency() {
    for v in VENUES {
        let text = std::fs::read_to_string(root().join(format!("src/venues/{v}/mod.rs"))).unwrap();
        assert_eq!(unchecked(&text), Vec::<String>::new(), "{v}: метод отвечает за основную пару");
    }
}

#[test]
fn guard_sees_a_method_without_check() {
    check_reading();
    let text = "impl Venue for X {\n    async fn quote(&self, a: &Pair) -> R {\n        self.b.quote(a).await\n    }\n    async fn trade(\n        &self,\n        req: TradeRequest,\n    ) -> R {\n        \
                crate::gateway::pair_cash::only_base(ctx::ID, &req.cash)?;\n        go()\n    }\n    fn id(&self) -> VenueId {\n        x()\n    }\n}\n";
    assert_eq!(unchecked(text), ["quote"]);
}

/// Снимок стакана по REST, когда ставка пары уже получена.
async fn rest(s: &Shop, on: &Pair) -> arb::gateway::frozen::QuoteSnapshot {
    for _ in 0..400 {
        if s.x.rest_book_prerequisite(on).is_ok() {
            return s.x.quote_rest(on, Side::Sell).await.unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{}: ставки {on} нет", s.v);
}

async fn two_pairs(v: &'static str) {
    let s = shop("two", v).await;
    let c = coin(v);
    let (_rx, tickers, pairs) = s.subscribe(three(v), &["USDT", "USDC"]).await;
    // Одно событие несёт все валюты сразу; список tickers — пары к основной.
    let base: Vec<_> = three(v).into_iter().filter(|p| p.cash().is_base()).map(|p| p.ticker.clone()).collect();
    assert_eq!(tickers, base);
    let names: Vec<_> = pairs.iter().map(|p| pair(&p.ticker, p.cash.clone())).collect();
    assert_eq!(names, three(v));
    // Каналы — по символу каждой пары; переподписка одной не заменяет другую.
    for quote in ["USDT", "USDC"] {
        s.wait_sent(&topic(v, c, quote), 1).await;
    }
    let usdc = pair(c, named("USDC"));
    let count = |has: &str| s.sent_with(has).len();
    if !["kucoin", "phemex"].contains(&v) {
        // У KuCoin тема общая на пачку до 100 символов — переподписка пары переподписывает пачку; у Phemex отписки одной пары нет.
        let before = count(&topic(v, c, "USDT"));
        s.x.resubscribe_pair("market-1", &usdc).await.unwrap();
        s.wait_sent(&topic(v, c, "USDC"), 3).await;
        assert_eq!(count(&topic(v, c, "USDT")), before, "{v}: другая пара не тронута");
    }
    // Стакан, ставка и валюта комиссии — своей пары.
    for (cash, quote, bid, rate) in [(BASE, "USDT", 1, "0.001"), (named("USDC"), "USDC", 2, "0.002")] {
        let on = pair(c, cash.clone());
        let shot = rest(&s, &on).await;
        let book = shot.book().unwrap();
        assert_eq!((&book.cash, book.bids[0].price), (&cash, Decimal::from(bid)), "{v} {on}");
        let q = shot.quote(Decimal::TEN).await.unwrap();
        assert_eq!((&q.cash, q.costs[0].asset.as_str()), (&cash, quote), "{v} {on}");
        assert_eq!(q.costs[0].amount, Decimal::from(bid * 10) * rate.parse::<Decimal>().unwrap(), "{v} {on}");
        let version = s.x.book_version(&on).await.unwrap();
        match version.print {
            Some(p) => assert_eq!(p.rest.bids[0].price, Decimal::from(bid), "{v} {on}: сверка — со своей парой"),
            // Gate сверяет номер книги, а не уровни: спрошена своя пара.
            None => assert!(s.has(&s.e.srv.last("GET /spot/order_book?"), c, quote), "{v} {on}"),
        }
    }
    // Ордер — в символ своей валюты.
    for (cash, quote) in [(BASE, "USDT"), (named("USDC"), "USDC")] {
        let _ = s.buy(&pair(c, cash)).await;
        let sent = s.orders();
        assert!(s.has(sent.last().unwrap(), c, quote), "{v}: {sent:?}");
    }
    assert_eq!(s.orders().len(), 2);
    if ["okx", "kraken", "phemex"].contains(&v) {
        // Эти биржи единицу суммы не называют и ордер расчётного круга не сверяют — отвечает контракт: «нет».
        assert_eq!(s.x.quote_unit(c, "USDT"), None);
        return;
    }
    // Расчёты ядра называют валюту словом: единица суммы и заявка — своей пары.
    assert!(s.x.quote_unit(c, "USDT").is_some() && s.x.quote_unit(c, "USDC").is_some() && s.x.quote_unit(c, "FDUSD").is_none());
    if ["bitget", "binance", "xt"].contains(&v) {
        // Шаги пар разные: у Bitget и XT — в записи, у Binance — составлены.
        assert_ne!(s.x.quote_unit(c, "USDT"), s.x.quote_unit(c, "USDC"));
    }
    let p = arb::gateway::pending::PendingRef::order(&symbol(v, c, "USDC"), "x", Decimal::ONE, &named("USDC"));
    assert!(s.x.matches_settlement_order(&p, c, "USDC") && !s.x.matches_settlement_order(&p, c, "USDT"));
}

#[tokio::test]
async fn mexc_two_pairs() {
    Box::pin(two_pairs("mexc")).await;
}

#[tokio::test]
async fn kucoin_two_pairs() {
    Box::pin(two_pairs("kucoin")).await;
}

#[tokio::test]
async fn bingx_two_pairs() {
    Box::pin(two_pairs("bingx")).await;
}

#[tokio::test]
async fn gate_two_pairs() {
    Box::pin(two_pairs("gate")).await;
}

#[tokio::test]
async fn bybit_two_pairs() {
    Box::pin(two_pairs("bybit")).await;
}

#[tokio::test]
async fn binance_two_pairs() {
    Box::pin(two_pairs("binance")).await;
}

#[tokio::test]
async fn bitget_two_pairs() {
    Box::pin(two_pairs("bitget")).await;
}

#[tokio::test]
async fn okx_two_pairs() {
    Box::pin(two_pairs("okx")).await;
}

#[tokio::test]
async fn htx_two_pairs() {
    Box::pin(two_pairs("htx")).await;
}

#[tokio::test]
async fn kraken_two_pairs() {
    Box::pin(two_pairs("kraken")).await;
}

#[tokio::test]
async fn phemex_two_pairs() {
    Box::pin(two_pairs("phemex")).await;
}

#[tokio::test]
async fn poloniex_two_pairs() {
    Box::pin(two_pairs("poloniex")).await;
}

#[tokio::test]
async fn xt_two_pairs() {
    Box::pin(two_pairs("xt")).await;
}

/// Poloniex держит пару обмена обратной, USDT_USDC: USDC → USDT — покупка USDT; платят USDC, комиссия — в USDT. Курс USDC в USDT —
/// обратный цене пары.
#[tokio::test]
async fn poloniex_pair_is_inverse() {
    let v = "poloniex";
    let s = shop("inverse", v).await;
    let ok = |start: &str, has: &str, body: serde_json::Value| s.e.srv.on_has(start, has, Some((200, body)));
    ok("GET /markets/", "USDT_USDC", serde_json::json!({"time": 1, "scale": "0.00001", "asks": ["1.00025", "5000"], "bids": ["1.00015", "5000"], "ts": 1}));
    let _rx = s.subscribe(three(v), &["USDT", "USDC"]).await;
    let on = swap(v);
    assert_eq!((on.ticker.as_str(), on.cash()), ("USDT", &named("USDC")));
    rest(&s, &on).await;
    let q = s.x.quote_rest(&on, Side::Buy).await.unwrap().quote(Decimal::ONE_HUNDRED).await.unwrap();
    // 100 USDT стоят 100,025 USDC: за 1 USDC — 1 / 1,00025 USDT.
    assert_eq!((q.cash.clone(), q.avg_price), (named("USDC"), "1.00025".parse().unwrap()));
    assert_eq!((q.costs[0].asset.as_str(), q.costs[0].amount), ("USDT", "0.1".parse().unwrap()));
    ok("POST /orders ", "USDT_USDC", serde_json::json!({"id": "9", "clientOrderId": ""}));
    let state = serde_json::json!({"id": "9", "symbol": "USDT_USDC", "side": "BUY", "state": "FILLED", "quantity": "100", "filledQuantity": "100",
                                   "filledAmount": "100.025"});
    ok("GET /orders/", "/orders/9", state);
    ok("GET /orders/", "/orders/9/trades", serde_json::json!([{"quantity": "100", "feeAmount": "0.1", "feeCurrency": "USDT"}]));
    let mut req = s.ask(&on, Side::Buy);
    req.worst_price = arb::core::types::OwnPx::for_test("1.0004".parse().unwrap());
    let r = s.x.trade(req).await.unwrap_or_else(|e| panic!("{}", e.message));
    let order = s.orders().remove(0);
    assert!(s.has(&order, "USDT", "USDC") && order.contains("\"side\":\"BUY\"") && order.contains("\"quantity\":\"100\""), "{order}");
    assert_eq!((r.filled_qty, r.filled_qty * r.avg_price), (Decimal::ONE_HUNDRED, "100.025".parse().unwrap()));
    assert_eq!((r.fee_in("USDT"), r.fee_in("USDC")), ("0.1".parse().unwrap(), Decimal::ZERO));
}

/// HTX: у одной валюты пара снята с торгов — другая торгуется; и наоборот.
#[tokio::test]
async fn htx_offline_pair_does_not_close_other() {
    let v = "htx";
    for (off, on, cash) in [("USDC", "USDT", BASE), ("USDT", "USDC", named("USDC"))] {
        let s = shop(if off == "USDC" { "off-usdc" } else { "off-usdt" }, v).await;
        let mut gone = row(v, coin(v), off);
        gone["state"] = serde_json::json!("offline");
        listing(&s.e, v, vec![gone, row(v, coin(v), on), swap_row(v)]);
        let (_rx, tickers, pairs) = s.subscribe(three(v), &["USDT", "USDC"]).await;
        assert_eq!(tickers.contains(&coin(v).to_string()), on == "USDT", "тикеры — пары к основной валюте");
        let open = |c: &Cash| pairs.iter().find(|p| p.ticker == coin(v) && p.cash == *c).unwrap().api_sell;
        let other = if cash == BASE { named("USDC") } else { BASE };
        assert!(open(&cash) && !open(&other), "{off}");
        let _ = s.buy(&pair(coin(v), cash)).await;
        assert!(s.has(&s.orders()[0], coin(v), on), "{off}");
        assert_eq!(s.buy(&pair(coin(v), other)).await.unwrap_err().code, ErrorCode::OrderRejected, "{off}");
        assert_eq!(s.orders().len(), 1, "{off}");
        s.wait_sent(&symbol(v, coin(v), on), 1).await;
        assert!(s.sent_with(&symbol(v, coin(v), off)).is_empty(), "{off}: стакан снятой пары не подписан");
    }
}

/// Phemex отдаёт ставки по валюте: запрос — на каждую; сбой одной валюты ставок другой не снимает.
#[tokio::test]
async fn phemex_asks_fees_of_each_currency() {
    let s = shop("fees", "phemex").await;
    s.e.srv.on_has(fee_path("phemex"), "quoteCurrency=USDC", Some((500, serde_json::json!({}))));
    let _rx = s.subscribe(three("phemex"), &["USDT", "USDC"]).await;
    rest(&s, &pair("LINK", BASE)).await;
    for _ in 0..400 {
        if s.e.srv.all(fee_path("phemex")).len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let asked = s.e.srv.all(fee_path("phemex"));
    assert!(asked[0].contains("quoteCurrency=USDT") && asked[1].contains("quoteCurrency=USDC"), "{asked:?}");
    assert_eq!(s.x.rest_book_prerequisite(&pair("LINK", named("USDC"))).unwrap_err().code, ErrorCode::StaleData);
}

/// Phemex: круг сетей спрашивает монеты обеих валют один раз и обе валюты.
#[tokio::test]
async fn phemex_networks_know_every_currency() {
    let s = shop("nets", "phemex").await;
    s.set("venue.bsc_network", serde_json::json!("BEP20")).await;
    s.set("venue.networks_requests_per_min", serde_json::json!(100)).await;
    let _rx = s.subscribe(three("phemex"), &["USDT", "USDC"]).await;
    let _ = s.x.coin_networks().await;
    let asked = |c: &str| s.e.srv.all("GET /").iter().filter(|l| l.contains(&format!("currency={c}"))).count();
    for _ in 0..600 {
        if ["LINK", "USDC", "USDT"].iter().all(|c| asked(c) > 0) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{:?}", s.e.srv.all("GET /"));
}

/// XT при прежней версии справочника списка не присылает. Новая валюта: версия не посылается; валюты те же — посылается, и ответ без списка
/// оставляет пары обеих.
#[tokio::test]
async fn xt_version_is_of_the_loaded_currencies() {
    let s = shop("version", "xt").await;
    let ctx = ctx_619!(xt, s.e);
    let all = arb::venues::xt::symbols::Symbols::default();
    let asked = || s.e.srv.last(listing_path("xt")).contains("version=1");
    all.refresh(&ctx).await.unwrap();
    all.quote.take("xt", vec!["USDT".into(), "USDC".into()], &[]).unwrap();
    all.refresh(&ctx).await.unwrap();
    assert!(!asked(), "новая валюта — весь список");
    s.e.srv.on(listing_path("xt"), Some((200, serde_json::json!({"rc": 0, "mc": "SUCCESS", "ma": [], "result": {"time": 2, "version": "1"}}))));
    assert_eq!(all.refresh(&ctx).await.unwrap(), 3);
    assert!(asked());
    let fee = |cash| all.taker_fee(&pair("LINK", cash)).unwrap();
    assert_eq!((fee(BASE), fee(named("USDC"))), ("0.001".parse().unwrap(), "0.002".parse().unwrap()));
}

/// Стаканы в памяти: снятие, подтверждение и стакан из REST у одной пары не трогают другую.
macro_rules! books_case {
    ($s:expr, $m:ident $(, $symbol:literal)?) => {{
        use arb::venues::$m::{book::Books, fees::Fees};
        let ctx = ctx_619!($m, $s.e, taps);
        let (b, fees) = (Books::default(), Fees::default());
        let (usdt, usdc) = (pair("CAKE", BASE), pair("CAKE", named("USDC")));
        let now = || chrono::Utc::now().timestamp_millis();
        let alive = Arc::new(std::sync::atomic::AtomicI64::new(now()));
        let levels = |bid: i64| BookPrint {
            bids: vec![arb::core::types::PriceLevel { price: bid.into(), qty: Decimal::TEN }],
            asks: vec![],
        };
        let put = |on: &Pair, bid| b.put(arb::gateway::rest_book::from_print($s.x.id(), on, &levels(bid), now()).unwrap(), alive.clone());
        let best = |on: &Pair| b.print(on, 5).map(|p| p.bids[0].price);
        put(&usdt, 1);
        put(&usdc, 2);
        assert_eq!((best(&usdt), best(&usdc)), (Some(1.into()), Some(2.into())));
        b.drop_pair(&usdc);
        assert_eq!((best(&usdt), best(&usdc)), (Some(1.into()), None));
        assert!(b.put_rest($s.x.id(), &usdc, &levels(3), now(), now()).is_err(), "пара не подписана");
        b.bind(&[(usdc.clone(), "X".to_string())], &alive);
        let book = b.put_rest($s.x.id(), &usdc, &levels(3), now(), now()).unwrap();
        assert_eq!((book.cash, best(&usdt), best(&usdc)), (named("USDC"), Some(1.into()), Some(3.into())));
        // Кадры старше срока: подтверждена одна пара — вторая остаётся старой. Дальше срока — ставка, её здесь нет.
        $s.set("venue.book_stale_ms", serde_json::json!(1)).await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let why = |on: &Pair| b.freeze(&ctx, &fees, $($symbol,)? on, Side::Sell).unwrap_err().message;
        b.confirm(&usdc, now() + 60_000);
        assert!(why(&usdc).contains("ставк") && why(&usdt).contains("кадра стакана пары нет"), "{} | {}", why(&usdc), why(&usdt));
        b.confirm(&usdt, now() + 60_000);
        b.unconfirm(&usdc);
        assert!(why(&usdt).contains("ставк") && why(&usdc).contains("кадра стакана пары нет"));
        assert!(why(&usdc).contains("CAKE/USDC"), "{}", why(&usdc));
    }};
}

#[tokio::test]
async fn books_of_two_pairs_live_apart() {
    let s = shop("books", "mexc").await;
    books_case!(s, mexc);
    let s = shop("books", "kucoin").await;
    books_case!(s, kucoin, "CAKE-USDT");
    let s = shop("books", "bingx").await;
    books_case!(s, bingx);
}

/// Набор ядра: нужная валюта, которой в справочнике нет, — «перечитывается»; лишняя не мешает; вне набора — отказ.
#[tokio::test]
async fn loaded_set_accepts_each() {
    let s = shop("set", "kucoin").await;
    let (q, set, v) = (arb::gateway::symbols_quote::LoadedQuote::default(), &s.e.settings, "kucoin");
    let list = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(q.needed("USDT"), [(BASE, "USDT".to_string())]);
    q.take(v, list(&["USDC", "USDT"]), &three(v)).unwrap();
    assert_eq!(q.needed("USDT"), [(BASE, "USDT".to_string()), (named("USDC"), "USDC".to_string())]);
    q.set("USDT");
    assert!(q.stale(set, v) && q.check(set, v).is_ok(), "основная верна, но USDC ещё не загружена");
    assert_eq!(q.check_pair(set, v, &named("USDC")).unwrap_err().code, ErrorCode::StaleData);
    q.set_all(list(&["USDT", "USDC", "FDUSD"]));
    assert!(!q.stale(set, v));
    for cash in [BASE, named("USDC")] {
        q.check_pair(set, v, &cash).unwrap();
        q.sure(v, &cash).unwrap();
    }
    assert_eq!(q.sure(v, &named("FDUSD")).unwrap_err().code, ErrorCode::NotApplicable);
    // Пара вне набора — отказ, прежний набор цел.
    assert!(q.take(v, list(&["USDT"]), &three(v)).is_err());
    q.sure(v, &named("USDC")).unwrap();
}

/// Нужной ядру валюты в справочнике ещё нет: ордер в основной паре справочник не ждёт, подписка — перечитывает.
#[tokio::test]
async fn missing_currency_does_not_delay_base_order() {
    macro_rules! case {
        ($m:ident, $v:literal $(, $f:ident)*) => {{
            let s = shop("late", $v).await;
            let ctx = ctx_619!($m, s.e $(, $f)*);
            let all = arb::venues::$m::symbols::Symbols::default();
            all.ensure_fresh(&ctx).await.unwrap();
            all.quote.take($v, vec!["USDT".into(), "USDC".into()], &[]).unwrap();
            all.ensure_pair(&ctx, &BASE).await.unwrap();
            assert_eq!(s.listings(), 1, "{}: ордер в основной паре не ждёт", $v);
            all.ensure_pair(&ctx, &named("USDC")).await.unwrap();
            assert_eq!(s.listings(), 2, "{}", $v);
            all.ensure_fresh(&ctx).await.unwrap();
            assert_eq!(s.listings(), 2, "{}", $v);
            all.rules(&ctx, coin($v), &named("USDC")).unwrap();
        }};
    }
    case!(mexc, "mexc", taps);
    case!(kucoin, "kucoin", taps);
    case!(bingx, "bingx", taps);
    case!(gate, "gate", taps);
    case!(bybit, "bybit", taps, private);
    case!(binance, "binance", taps);
    case!(bitget, "bitget");
    case!(okx, "okx");
    case!(htx, "htx");
    case!(kraken, "kraken", lane);
    case!(phemex, "phemex");
    case!(poloniex, "poloniex");
    case!(xt, "xt");
}

/// Кривая пара к USDC не останавливает торговлю к USDT: она пропущена, о ней одна запись в журнале. Кривая пара к основной валюте — как
/// прежде: справочник не принят.
#[tokio::test]
async fn bad_pair_of_other_currency_is_skipped() {
    let broken = |v: &str, quote: &str| broken(v, row(v, coin(v), quote));
    macro_rules! case {
        ($m:ident, $v:literal, $base_fails:literal $(, $f:ident)*) => {{
            let s = shop("bad", $v).await;
            let ctx = ctx_619!($m, s.e $(, $f)*);
            let all = arb::venues::$m::symbols::Symbols::default();
            all.quote.take($v, vec!["USDT".into(), "USDC".into()], &[]).unwrap();
            listing(&s.e, $v, vec![row($v, coin($v), "USDT"), broken($v, "USDC"), swap_row($v)]);
            for _ in 0..2 {
                assert_eq!(all.refresh(&ctx).await.unwrap(), 2, "{}", $v);
            }
            all.rules(&ctx, coin($v), &BASE).unwrap();
            assert_eq!(all.rules(&ctx, coin($v), &named("USDC")).unwrap_err().code, ErrorCode::BadResponse, "{}", $v);
            s.e.journal.flushed().await;
            let log = s.e.journal.list(100, None).await.unwrap();
            let said: Vec<_> = log.iter().filter(|x| x.kind == "venue.symbols").map(|x| x.message.as_str()).collect();
            assert!(said.len() == 1 && said[0].contains(&symbol($v, coin($v), "USDC")), "{}: {said:?}", $v);
            listing(&s.e, $v, vec![broken($v, "USDT"), row($v, coin($v), "USDC"), swap_row($v)]);
            assert_eq!(all.refresh(&ctx).await.is_err(), $base_fails, "{}", $v);
        }};
    }
    case!(mexc, "mexc", true, taps);
    case!(bingx, "bingx", true, taps);
    case!(gate, "gate", true, taps);
    case!(bybit, "bybit", true, taps, private);
    case!(binance, "binance", true, taps);
    case!(xt, "xt", true);
    // KuCoin, Bitget, OKX, HTX, Kraken, Phemex и Poloniex пропускают любую неразборчивую пару и раньше.
    case!(kucoin, "kucoin", false, taps);
    case!(bitget, "bitget", false);
    case!(okx, "okx", false);
    case!(htx, "htx", false);
    case!(kraken, "kraken", false, lane);
    case!(phemex, "phemex", false);
    case!(poloniex, "poloniex", false);
}

/// USDC убрали из списка, но обмен не кончен: пока ядро просит её пары, справочник перечитан с ними и ордер уходит. Не просит — отказ.
#[tokio::test]
async fn dropped_currency_keeps_swap_pair() {
    for v in MULTI {
        let s = shop("dropped", v).await;
        let (swap, held) = (swap(v), pair(coin(v), named("USDC")));
        let to = if v == "poloniex" { "USDC" } else { "USDT" };
        s.set("venue.symbols_refresh_s", serde_json::json!(1)).await;
        let _rx = s.subscribe(vec![swap.clone(), held.clone(), pair(coin(v), BASE)], &["USDT", "USDC"]).await;
        let read = s.listings();
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        for (on, quote) in [(&swap, to), (&held, "USDC")] {
            let _ = s.buy(on).await;
            assert!(s.has(s.orders().last().unwrap(), &on.ticker, quote), "{v} {on}: {:?}", s.orders());
        }
        assert!(s.listings() > read, "{v}: справочник перечитан");
        let _rx = s.subscribe(vec![pair(coin(v), BASE)], &[]).await;
        assert_eq!(s.buy(&held).await.unwrap_err().code, ErrorCode::NotApplicable, "{v}");
        assert_eq!(s.orders().len(), 2, "{v}");
    }
}

/// Список [USDC, FDUSD] без USDT: ядро просит и USDT — пара USDC/USDT загружена (K и обмен).
#[tokio::test]
async fn known_includes_usdt() {
    let s = shop("usdt", "kucoin").await;
    s.set("venue.quote_asset", serde_json::json!("USDC")).await;
    let swap = pair("USDC", named("USDT"));
    let (_rx, _, pairs) = s.subscribe(vec![swap.clone(), pair(coin("kucoin"), BASE)], &["USDC", "FDUSD", "USDT"]).await;
    let names: Vec<_> = pairs.iter().map(|p| (p.ticker.as_str(), p.cash.clone())).collect();
    assert_eq!(names, [("USDC", named("USDT")), (coin("kucoin"), BASE)]);
    let _ = s.buy(&swap).await;
    let _ = s.buy(&pair(coin("kucoin"), BASE)).await;
    let sent = s.orders();
    assert!(s.has(&sent[0], "USDC", "USDT") && s.has(&sent[1], coin("kucoin"), "USDC"), "{sent:?}");
}

/// Круг ставок идёт в порядке подписки: пара обмена — первой (9.3).
#[tokio::test]
async fn swap_pair_fee_comes_first() {
    // У остальных ставки всех пар или пачки приходят одним ответом (у XT — со справочником).
    for v in ["mexc", "bingx", "gate", "bybit", "binance", "okx"] {
        let s = shop("fees", v).await;
        let _rx = s.subscribe(three(v), &["USDT", "USDC"]).await;
        rest(&s, &pair(coin(v), named("USDC"))).await;
        let asked = s.e.srv.all(fee_path(v));
        assert!(asked[0].contains(&symbol(v, "USDC", "USDT")) && asked[2].contains(&symbol(v, coin(v), "USDC")), "{v}: {asked:?}");
    }
}

/// Коридор продажи KuCoin — доля своей пары: в записи у LINK-USDT 0,02, у LINK-USDC 0,05.
#[tokio::test]
async fn sell_band_of_one_pair_keeps_other() {
    let s = shop("band", "kucoin").await;
    let _rx = s.subscribe(three("kucoin"), &["USDT", "USDC"]).await;
    for (cash, want) in [(BASE, "0.02"), (named("USDC"), "0.05")] {
        let b = s.x.sell_band(&pair(coin("kucoin"), cash)).await.unwrap().unwrap();
        assert_eq!(b.limit_below_best, Some(want.parse().unwrap()));
    }
}

/// Делистинг — по всем нужным валютам, с валютой пары; снятие X/USDC не закрывает X/USDT.
#[tokio::test]
async fn delisted_pair_names_its_currency() {
    let at = chrono::Utc::now().timestamp() + 86_400;
    // У Kraken, Poloniex и XT официального источника делистинга в адаптере нет.
    for v in MULTI.into_iter().filter(|v| !["kraken", "poloniex", "xt"].contains(v)) {
        let s = shop("delist", v).await;
        let mut gone = row(v, coin(v), "USDC");
        match v {
            "bingx" => gone["status"] = serde_json::json!(29),
            "mexc" | "kucoin" => gone["st"] = serde_json::json!(true),
            "gate" => gone["delisting_time"] = serde_json::json!(at),
            "bybit" => gone["stTag"] = serde_json::json!("1"),
            "bitget" => gone["offTime"] = serde_json::json!((at * 1000).to_string()),
            "okx" => gone["expTime"] = serde_json::json!((at * 1000).to_string()),
            // HTX и Phemex называют снятие отдельным справочником.
            "htx" => {
                let row = |q: &str, dl: bool| serde_json::json!({"symbol": symbol(v, coin(v), q), "bc": "eth", "qc": q.to_lowercase(), "state": "online", "dl": dl, "tca": at * 1000});
                let all = serde_json::json!({"status": "ok", "data": [row("USDT", false), row("USDC", true)]});
                s.e.srv.on("GET /v1/settings/common/symbols", Some((200, all)));
            }
            "phemex" => {}
            // Binance называет символы отдельным графиком (документация Spot Delist Schedule); символ чужой валюты пропускается.
            _ => {
                let plan = serde_json::json!([{"delistTime": at * 1000, "symbol": [symbol(v, coin(v), "USDC"), symbol(v, coin(v), "FDUSD")]}]);
                s.e.srv.on("GET /sapi/v1/spot/delist-schedule", Some((200, plan)));
            }
        }
        listing(&s.e, v, vec![row(v, coin(v), "USDT"), gone, swap_row(v)]);
        if v == "phemex" {
            // Начало пути — то же, что у справочника: ответ ставится после него.
            let row = |q: &str, ms: i64| serde_json::json!({"symbol": symbol(v, coin(v), q), "type": "Spot", "status": "Listed", "baseCurrency": coin(v),
                "quoteCurrency": q, "timeline": [0, 0, 0, ms]});
            let all = serde_json::json!({"code": 0, "msg": "", "data": {"products": [row("USDT", 0), row("USDC", at * 1000)]}});
            s.e.srv.on("GET /public/products-plus", Some((200, all)));
        }
        let _rx = s.subscribe(three(v), &["USDT", "USDC"]).await;
        let got = s.x.delistings().await.unwrap();
        let items: Vec<_> = got.items.iter().map(|i| (i.ticker.as_str(), i.cash.clone())).collect();
        assert_eq!(items, [(coin(v), named("USDC"))], "{v}");
        assert!(got.find(coin(v), &Cash::Base, true).is_none(), "{v}: пара к основной валюте торгуется");
    }
}
