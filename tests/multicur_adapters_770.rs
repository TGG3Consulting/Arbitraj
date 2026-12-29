//! Файл: tests/multicur_adapters_770.rs
//! Что делает: решение 770 (критик П0.3, О2) — адаптер биржи, который держит одну валюту, на пару в другой отвечает отказом, а не за
//! основную пару: котировка, снимки, ордера, проверка ордера, подписка, переподписка и версия стакана. Настоящие адаптеры 14 бирж
//! ходят в локальный сервер: до биржи не доходит ни один запрос. Сторож — проверка стоит у каждого метода с парой.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, guard_770_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod guard_770_common;

use std::sync::Arc;

use arb::core::types::{Asset, Cash, Pair, Side, TradeRequest};
use arb::gateway::contract::Venue;
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::gateway::feed_health::BookPrint;
use rust_decimal::Decimal;

use band_688_common as bench;
use guard_770_common::{check_reading, code, root};

const VENUES: [&str; 14] =
    ["binance", "bingx", "bitget", "bybit", "coinex", "gate", "htx", "kraken", "kucoin", "mexc", "okx", "phemex", "poloniex", "xt"];

/// Методы с парой, которым проверка не нужна: ордер уже отправлен и ищется по ID; учёт потока сам хранит пары.
const FREE: [&str; 3] = ["resolve_trade", "inspect_settlement_order", "feed_health_for"];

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

fn refused<T>(v: &str, what: &str, r: GatewayResult<T>) {
    let e = r.err().unwrap_or_else(|| panic!("{v} {what}: ответ за чужую пару"));
    assert_eq!(e.code, ErrorCode::NotApplicable, "{v} {what}: {}", e.message);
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
    assert!(quote.code == ErrorCode::NotApplicable && quote.message.contains(&format!("{v}: пар к USDC")), "{}", quote.message);
    refused(v, "quote_fills", x.quote_fills(&on, Side::Sell, Decimal::ONE).await);
    refused(v, "quote_snapshot", x.quote_snapshot(&on, Side::Sell).await);
    refused(v, "quote_rest", x.quote_rest(&on, Side::Sell).await);
    refused(v, "quote_deep", x.quote_deep(&on, Side::Sell, 5000).await);
    refused(v, "trade", x.trade(order()).await);
    refused(v, "trade_market_sell", x.trade_market_sell(order()).await);
    refused(v, "check_order", x.check_order(&order()).await);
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
    let sure = |t: &str| t.contains("pair_cash::only_base") || t.contains("cash().is_base()");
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
