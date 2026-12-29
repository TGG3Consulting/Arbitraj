//! Файл: tests/band_sell_688.rs
//! Что проверяет: решение 688 — обёртка venues/band_sell.rs на ответах, заданных тестом (проверка механизма, составлено по
//! документации): каждая строка таблицы «что получает ядро», предел попыток, общий предел с делением объёма (686), свежесть стакана.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::{band_sell,band_price,band_low,cut_sell}, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use arb::core::types::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::pending::PendingRef;
use arb::gateway::price_band::PriceBand;
use arb::settings::value::Scope;
use arb::venues::band_low::{Low, any_price};
use arb::venues::band_price::{Pair, tick_up};
use arb::venues::{band_sell, cut_sell, phemex, poloniex};
use rust_decimal::Decimal;
use serde_json::json;

const MAX: &str = "stuck.unsent_retries_max";

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn req(side: Side, qty: &str, worst: &str) -> TradeRequest {
    TradeRequest {
        venue: VenueId("poloniex".into()),
        asset: Asset { chain: None, ticker: "FAR".into(), contract: None },
        side,
        qty: d(qty),
        worst_price: arb::core::types::OwnPx::for_test(d(worst)),
        deal_id: "d688".into(),
        route: None,
        exit_position: side == Side::Sell,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

type Reply = Box<dyn Fn(TradeRequest) -> GatewayResult<TradeResult> + Send + Sync>;

/// Биржа теста: ответы по порядку (последние — «ниже предела»), стакан, предел, журнал ордеров.
struct Shop {
    e: lost::Env,
    replies: Mutex<VecDeque<Reply>>,
    orders: Mutex<Vec<(Decimal, Decimal)>>,
    book: Option<Vec<PriceLevel>>,
    limit: Option<GatewayResult<Option<PriceBand>>>,
    asked: AtomicU64,
    ioc: bool,
    low: fn(&GatewayError) -> Low,
}

fn price_error() -> GatewayError {
    GatewayError::new(ErrorCode::PriceOutOfRange, None, "биржа: цена вне предела").with_raw("{}")
}

/// Ответ-ошибка.
fn fail(e: GatewayError) -> Reply {
    Box::new(move |_| Err(e.clone()))
}

/// Исполнено `qty` монет.
fn fill(qty: &'static str) -> Reply {
    Box::new(move |r| {
        let got = d(qty);
        let status = if got.is_zero() {
            TradeStatus::NotFilled
        } else if got < r.qty {
            TradeStatus::PartiallyFilled
        } else {
            TradeStatus::Filled
        };
        Ok(TradeResult {
            status,
            filled_qty: got,
            avg_price: r.worst_price.get(),
            fees: vec![],
            venue_ref: "2".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
            request: r,
        })
    })
}

/// Стакан теста: 10 по 3, 20 по 2, 1000 по 1.
fn book() -> Vec<PriceLevel> {
    [("3", "10"), ("2", "20"), ("1", "1000")].map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).to_vec()
}

fn above(min: &str) -> Option<GatewayResult<Option<PriceBand>>> {
    Some(Ok(Some(PriceBand { sell_min: Some(d(min)), ..PriceBand::default() })))
}

impl Shop {
    async fn new(test: &str, max: Option<u64>, replies: Vec<Reply>) -> Shop {
        let e = lost::env(&format!("688-s-{test}"), "poloniex", &[], &[]).await;
        if let Some(n) = max {
            e.settings.set(MAX, Scope::Global, Some(json!(n)), "тест").await.unwrap();
        }
        Shop {
            e,
            replies: Mutex::new(replies.into()),
            orders: Mutex::default(),
            book: Some(book()),
            limit: None,
            asked: AtomicU64::new(0),
            ioc: true,
            low: any_price,
        }
    }

    async fn place(&self, r: TradeRequest) -> GatewayResult<TradeResult> {
        self.orders.lock().unwrap().push((r.qty, r.worst_price.get()));
        let next = self.replies.lock().unwrap().pop_front();
        next.map_or_else(|| Err(price_error()), |f| f(r))
    }

    async fn ask_limit(&self) -> GatewayResult<Option<PriceBand>> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.limit.clone().unwrap_or(Ok(None))
    }

    async fn band(&self, r: TradeRequest, spent: &AtomicU64) -> GatewayResult<TradeResult> {
        let band = band_sell::Band {
            settings: &self.e.settings,
            journal: &self.e.journal,
            venue: "poloniex",
            post: "POST /orders",
            low: self.low,
            spent,
        };
        let pair = |_: &arb::core::types::Pair| {
            let ok = |q: Decimal, p: Decimal| q * p >= Decimal::ONE;
            Some(Pair { ioc: self.ioc, up: tick_up(d("0.1")), step: Decimal::ONE, ok: Box::new(ok) })
        };
        let bids = |_: arb::core::types::Pair| async move { self.book.clone() };
        band_sell::trade(band, r, pair, |_| self.ask_limit(), bids, |r| self.place(r)).await
    }

    async fn sell(&self, qty: &str, worst: &str) -> GatewayResult<TradeResult> {
        self.band(req(Side::Sell, qty, worst), &AtomicU64::new(0)).await
    }

    /// Цены поставленных ордеров.
    fn prices(&self) -> Vec<String> {
        self.orders.lock().unwrap().iter().map(|o| o.1.normalize().to_string()).collect()
    }

    async fn notes(&self) -> Vec<String> {
        let all = self.e.journal.list(100, None).await.unwrap();
        all.into_iter().filter(|r| r.message.contains("решение 688")).map(|r| r.message).collect()
    }
}

/// Продана часть: факт одного ордера, в запросе — исходные количество и цена.
#[tokio::test]
async fn the_part_is_reported_with_the_original_request() {
    let mut s = Shop::new("part", Some(3), vec![fail(price_error()), fill("30")]).await;
    s.limit = above("1.5");
    let r = s.sell("100", "1").await.unwrap();
    assert_eq!(*s.orders.lock().unwrap(), [(d("100"), d("1")), (d("100"), d("1.5"))]);
    assert_eq!((r.filled_qty, r.status), (d("30"), TradeStatus::PartiallyFilled));
    assert_eq!((r.request.qty, r.request.worst_price.get()), (d("100"), d("1")));
    let n = s.notes().await;
    assert!(n.len() == 1 && n[0].contains("просили 100 по 1, пробовали цены: 1.5; исполнено 30"), "{n:#?}");
}

/// Ничего не продано: ядро получает первый отказ — тот же код и сырой ответ, пояснение впереди.
#[tokio::test]
async fn nothing_sold_returns_the_first_refusal() {
    let e = |code, raw: Option<&str>| {
        let e = GatewayError::new(code, None, "второй");
        raw.map_or(e.clone(), |r| e.with_raw(r))
    };
    let cases: [(&str, Reply); 5] = [
        ("zero", fill("0")),
        ("not-filled", fail(e(ErrorCode::OrderNotFilled, Some("{}")))),
        ("local", fail(e(ErrorCode::OrderRejected, None))),
        ("funds", fail(e(ErrorCode::InsufficientBalance, Some("{}")))),
        ("again", fail(price_error())),
    ];
    for (name, second) in cases {
        let mut s = Shop::new(name, Some(1), vec![fail(price_error()), second]).await;
        s.limit = above("1.5");
        let x = s.sell("100", "1").await.unwrap_err();
        assert_eq!(s.prices(), ["1", "1.5"], "{name}");
        assert_eq!((x.code, x.raw.as_deref()), (ErrorCode::PriceOutOfRange, Some("{}")), "{name}");
        assert_eq!(x.message, "пробовали и по 1.5 — не продано: биржа: цена вне предела", "{name}");
    }
}

/// Новый ордер отклонён ВЕРХНИМ пределом (не наше) — первый отказ, третьего ордера нет.
#[tokio::test]
async fn an_upper_limit_refusal_ends_the_search() {
    let raw = r#"{"code":21310}"#;
    let upper = poloniex::errors::from_code(400, "21310", "max", poloniex::errors::Op::Trade, raw);
    let first = poloniex::errors::from_code(400, "21311", "min", poloniex::errors::Op::Trade, r#"{"code":21311}"#);
    let mut s = Shop::new("upper", Some(3), vec![fail(first), fail(upper)]).await;
    (s.limit, s.low) = (above("1.5"), poloniex::errors::low);
    let x = s.sell("100", "1").await.unwrap_err();
    assert_eq!(s.prices(), ["1", "1.5"]);
    assert_eq!((x.code, x.raw.as_deref()), (ErrorCode::PriceOutOfRange, Some(r#"{"code":21311}"#)));
}

/// «Исход неизвестен» — как есть, со своим ID нового ордера; третьего ордера нет.
#[tokio::test]
async fn a_lost_reply_is_returned_with_its_own_id() {
    let p = PendingRef::order("FAR_USDT", "второй-id", d("100"), &arb::core::types::Cash::Base);
    let lost = GatewayError::new(ErrorCode::OutcomeUnknown, None, "ответа нет").pending(p);
    let mut s = Shop::new("lost", Some(3), vec![fail(price_error()), fail(lost)]).await;
    s.limit = above("1.5");
    let x = s.sell("100", "1").await.unwrap_err();
    assert_eq!(s.prices(), ["1", "1.5"]);
    assert_eq!(x.code, ErrorCode::OutcomeUnknown);
    assert_eq!(x.pending.unwrap().key(), "второй-id");
    assert_eq!(x.message, "после отказа по цене отправлено 100 по 1.5: ответа нет");
}

/// Другой отказ биржи (и при HTTP 5XX), снятие диапазоном исполнения, лимит запросов, нет связи — ошибка нового ордера.
#[tokio::test]
async fn other_errors_are_returned_as_they_are() {
    let e = |code| GatewayError::new(code, None, "второй").with_raw("{\"n\":2}");
    let list = [
        ("server", e(ErrorCode::OrderRejected), true),
        ("range", e(ErrorCode::OrderNotFilled).out_of_range(), false),
        ("limit", e(ErrorCode::RateLimited), false),
        ("offline", e(ErrorCode::Unreachable), false),
    ];
    for (name, second, noted) in list {
        let mut s = Shop::new(name, Some(3), vec![fail(price_error()), fail(second.clone())]).await;
        s.limit = above("1.5");
        let x = s.sell("100", "1").await.unwrap_err();
        assert_eq!(s.prices(), ["1", "1.5"], "{name}");
        assert_eq!((x.code, x.raw, x.out_of_range), (second.code, second.raw, second.out_of_range), "{name}");
        let want = if noted { "после отказа по цене отправлено 100 по 1.5: второй" } else { "второй" };
        assert_eq!(x.message, want, "{name}");
    }
}

/// Phemex: единый код остаётся OrderRejected — рыночного после такого отказа нет.
#[tokio::test]
async fn phemex_keeps_its_code() {
    let e = phemex::errors::from_code(200, "11055", "TE_PRICE_TOO_SMALL", phemex::errors::Op::Trade, r#"{"code":11055}"#);
    let mut s = Shop::new("phemex", Some(1), vec![fail(e.clone()), fail(e)]).await;
    s.low = phemex::errors::low;
    let x = s.sell("100", "1").await.unwrap_err();
    // Половина 50 — ещё по 1; четверть 25 — уже по 2.
    assert_eq!(s.prices(), ["1", "2"]);
    assert_eq!((x.code, x.raw.as_deref()), (ErrorCode::OrderRejected, Some(r#"{"code":11055}"#)));
}

/// Предел попыток: ордеров не больше 1 + N, цена строго растёт, количество прежнее; предел у биржи спрашивается один раз.
#[tokio::test]
async fn attempts_are_limited() {
    for (max, want) in [(1, vec!["1", "2"]), (2, vec!["1", "2", "3"]), (9, vec!["1", "2", "3"])] {
        let s = Shop::new(&format!("max-{max}"), Some(max), vec![]).await;
        let x = s.sell("100", "1").await.unwrap_err();
        assert_eq!(s.prices(), want, "N = {max}");
        assert!(s.orders.lock().unwrap().iter().all(|o| o.0 == d("100")));
        assert_eq!((x.code, s.asked.load(Ordering::Relaxed)), (ErrorCode::PriceOutOfRange, 1));
        assert!(x.message.starts_with(&format!("пробовали и по {}", want[1..].join(", "))), "{}", x.message);
    }
}

/// N = 0, не задана, FOK, покупка, чужой код — один ордер, ошибка прежняя слово в слово, ни предела, ни стакана не читаем.
#[tokio::test]
async fn the_old_path_is_untouched() {
    let other = GatewayError::new(ErrorCode::OrderRejected, None, "чужой код").with_raw("{}");
    for (name, max, ioc, side, first) in [
        ("zero", Some(0), true, Side::Sell, price_error()),
        ("unset", None, true, Side::Sell, price_error()),
        ("fok", Some(3), false, Side::Sell, price_error()),
        ("buy", Some(3), true, Side::Buy, price_error()),
        ("other", Some(3), true, Side::Sell, other),
    ] {
        let mut s = Shop::new(name, max, vec![fail(first.clone())]).await;
        (s.ioc, s.limit) = (ioc, above("1.5"));
        let x = s.band(req(side, "100", "1"), &AtomicU64::new(0)).await.unwrap_err();
        assert_eq!(s.prices(), ["1"], "{name}");
        assert_eq!((x.code, x.message, x.raw), (first.code, first.message, first.raw), "{name}");
        assert_eq!(s.asked.load(Ordering::Relaxed), 0, "{name}");
        assert!(s.notes().await.is_empty(), "{name}");
    }
    let s = Shop::new("done", Some(3), vec![fill("100")]).await;
    let r = s.sell("100", "1").await.unwrap();
    assert_eq!((r.filled_qty, s.prices().len(), s.asked.load(Ordering::Relaxed)), (d("100"), 1, 0));
}

/// Запрос предела: сбой и лимит запросов — цена по стакану; цена выше верхнего предела — стоп; стакан устарел — только по числу.
#[tokio::test]
async fn the_limit_request_and_a_stale_book() {
    for code in [ErrorCode::RateLimited, ErrorCode::Unreachable, ErrorCode::NotApplicable] {
        let mut s = Shop::new(&format!("limit-{code:?}"), Some(1), vec![]).await;
        s.limit = Some(Err(GatewayError::new(code, None, "предел не прочитан")));
        s.sell("100", "1").await.unwrap_err();
        assert_eq!(s.prices(), ["1", "2"], "{code:?}");
    }
    let mut s = Shop::new("wrong", Some(3), vec![]).await;
    s.limit = Some(Ok(Some(PriceBand { sell_max: Some(d("0.5")), ..PriceBand::default() })));
    let x = s.sell("100", "1").await.unwrap_err();
    assert_eq!((s.prices(), x.message), (vec!["1".to_string()], price_error().message));
    let n = s.notes().await;
    assert!(n[0].contains("пробовали цены: нет; цена выше верхнего предела 0.5"), "{n:#?}");
    for (name, limit, want) in [("stale-known", above("1.5"), vec!["1", "1.5"]), ("stale", None, vec!["1"])] {
        let mut s = Shop::new(name, Some(3), vec![]).await;
        (s.book, s.limit) = (None, limit);
        s.sell("100", "1").await.unwrap_err();
        assert_eq!(s.prices(), want, "{name}");
    }
}

/// Отказ с числом: берётся оно, предел у биржи не спрашивается; то же число во втором отказе (усечено) — цена по стакану.
#[tokio::test]
async fn a_named_limit_wins() {
    fn low(e: &GatewayError) -> Low {
        arb::venues::band_low::after(e, "lower than")
    }
    let named = || fail(GatewayError::new(ErrorCode::PriceOutOfRange, None, "Sell price cannot be lower than 1.4 USDT").with_raw("{}"));
    let mut s = Shop::new("named", Some(3), vec![named(), named(), fill("30")]).await;
    (s.limit, s.low) = (above("9"), low);
    let r = s.sell("100", "1").await.unwrap();
    assert_eq!(s.prices(), ["1", "1.4", "2"]);
    assert_eq!((r.filled_qty, s.asked.load(Ordering::Relaxed)), (d("30"), 0));
}

/// Меньше минимума пары у предела — второго ордера нет.
#[tokio::test]
async fn a_crumb_is_not_sold() {
    let mut s = Shop::new("crumb", Some(3), vec![]).await;
    s.limit = above("1.5");
    s.book = Some(vec![PriceLevel { price: d("2"), qty: d("0.4") }, PriceLevel { price: d("1"), qty: d("1000") }]);
    let x = s.sell("100", "1").await.unwrap_err();
    assert_eq!((s.prices(), x.message), (vec!["1".to_string()], price_error().message));
}

fn too_big() -> Reply {
    let raw = r#"{"code":21356,"message":"Reduce order size."}"#;
    fail(poloniex::errors::from_code(400, "21356", "Reduce order size.", poloniex::errors::Op::Trade, raw))
}

/// Деление объёма (686) снаружи, подбор цены внутри — как у Poloniex и CoinEx, счёт ордеров общий.
async fn both(s: &Shop, qty: &str) -> GatewayResult<TradeResult> {
    let spent = AtomicU64::new(0);
    let cut = cut_sell::Cut {
        settings: &s.e.settings,
        journal: &s.e.journal,
        venue: "poloniex",
        post: "POST /orders",
        asks: poloniex::errors::cut_size,
        spent: &spent,
    };
    cut_sell::trade(cut, req(Side::Sell, qty, "1"), |_| Some(Decimal::ONE), |r| s.band(r, &spent)).await
}

/// Цена → «уменьшите объём» → половина: она снова проходит предел; ордеров сверх первого вместе не больше N.
#[tokio::test]
async fn price_and_size_share_the_limit() {
    let script = || vec![fail(price_error()), too_big(), fail(price_error()), fill("30")];
    let mut s = Shop::new("both", Some(3), script()).await;
    s.limit = above("1.5");
    let r = both(&s, "100").await.unwrap();
    let want = [("100", "1"), ("100", "1.5"), ("50", "1"), ("50", "1.5")].map(|(q, p)| (d(q), d(p)));
    assert_eq!(*s.orders.lock().unwrap(), want);
    assert_eq!((r.filled_qty, r.request.qty, r.request.worst_price.get()), (d("30"), d("100"), d("1")));

    let mut s = Shop::new("both-2", Some(2), script()).await;
    s.limit = above("1.5");
    let x = both(&s, "100").await.unwrap_err();
    assert_eq!(*s.orders.lock().unwrap(), want[..3], "N = 2");
    assert_eq!(x.code, ErrorCode::OrderRejected, "после деления рыночного на весь объём нет: {}", x.message);

    let mut s = Shop::new("both-1", Some(1), script()).await;
    s.limit = above("1.5");
    let x = both(&s, "100").await.unwrap_err();
    assert_eq!(*s.orders.lock().unwrap(), want[..2], "N = 1: на деление попыток не осталось");
    assert_eq!((x.code, x.raw.unwrap().contains("21356")), (ErrorCode::OrderRejected, true));
}

/// Крайний случай: биржа чередует отказы — ордеров ровно 1 + N, а не (1 + N)².
#[tokio::test]
async fn mixed_refusals_never_exceed_the_limit() {
    for n in [3, 10] {
        let script = (0..200).map(|i| if i % 2 == 0 { fail(price_error()) } else { too_big() }).collect();
        let mut s = Shop::new(&format!("mix-{n}"), Some(n), script).await;
        s.limit = above("1.5");
        both(&s, "100000").await.unwrap_err();
        assert_eq!(s.orders.lock().unwrap().len() as u64, 1 + n);
    }
}

/// Как у KuCoin (решение 662): постановка сама поднимает цену до порога, и порог вырос между выбором цены и ордером — ушло 2,5
/// вместо 2. Отклонённой считается отправленная 2,5: та же цена второй раз не ставится, следующая — 3.
#[tokio::test]
async fn a_price_raised_inside_the_order_counts_as_refused() {
    let s = Shop::new("raised", Some(3), vec![]).await;
    let sent = std::sync::Arc::new(Mutex::new(Decimal::ZERO));
    let all = Mutex::new(vec![]);
    let floors = Mutex::new(VecDeque::from([d("1"), d("2.5"), d("2.5")]));
    let spent = AtomicU64::new(0);
    let band = band_sell::Band {
        settings: &s.e.settings,
        journal: &s.e.journal,
        venue: "kucoin",
        post: "POST /api/v1/hf/orders/sync",
        low: any_price,
        spent: &spent,
    };
    let pair = |_: &arb::core::types::Pair| {
        let (tick, at) = (tick_up(d("0.1")), sent.clone());
        let up = Box::new(move |v: Decimal| tick(v.max(*at.lock().unwrap())));
        Some(Pair { ioc: true, up, step: Decimal::ONE, ok: Box::new(|_, _| true) })
    };
    let order = |r: TradeRequest| {
        let price = r.worst_price.get().max(floors.lock().unwrap().pop_front().unwrap());
        *sent.lock().unwrap() = price;
        all.lock().unwrap().push(price);
        async { Err(price_error()) }
    };
    let bids = |_: arb::core::types::Pair| async { Some(book()) };
    let x = band_sell::trade(band, req(Side::Sell, "100", "1"), pair, band_sell::no_limit, bids, order).await.unwrap_err();
    assert_eq!(*all.lock().unwrap(), [d("1"), d("2.5"), d("3")], "{}", x.message);
}
