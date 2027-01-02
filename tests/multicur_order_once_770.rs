//! Файл: tests/multicur_order_once_770.rs
//! Что проверяет: решение 770, П2.4 — ордер со своим ID от ядра: с одним ID — один ордер; между записью ID и отправкой ни запроса справочника, ни другого
//! количества; рыночной продажи с ID от ядра нет; после перезапуска ордер находится по записи, сделанной до отправки. Настоящие адаптеры 13 бирж ходят в
//! локальный сервер, ответы составлены по документации.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use std::time::Duration;

use arb::core::types::{OwnPx, Pair, Side, TradeRequest, TradeStatus};
use arb::gateway::errors::ErrorCode;
use arb::settings::value::Scope;
use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, Shop, coin, listing, listing_path, live, other_id, pair, replies, row, shop, swap_row, three};
use rust_decimal::Decimal;
use serde_json::json;

fn on(v: &str) -> Pair {
    pair(coin(v), BASE)
}

/// Запросы после первых n: строка запроса и тело.
fn since(s: &Shop, n: usize) -> Vec<String> {
    s.e.srv.frames().into_iter().skip(n).map(|(h, b)| format!("{} {b}", h.lines().next().unwrap())).collect()
}

/// Справочник пар стал старше срока.
async fn expire(s: &Shop) {
    s.set("venue.symbols_refresh_s", json!(1)).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
}

/// Отказ по цене: обычная продажа ставит второй ордер внутри предела (решение 688), ордер со своим ID — один.
#[tokio::test]
async fn one_id_is_one_order() {
    // KuCoin и Poloniex новую цену берут только из стакана потока — тест ниже; у Kraken подбора цены нет.
    for v in bench::ALL.into_iter().filter(|v| bench::case(v).next.is_some()) {
        let e = bench::env("770-one", v, None, Some(3)).await;
        e.srv.on(bench::case(v).place, Some(bench::refusal(v)));
        let x = bench::venue(&e, v);
        let ask = || bench::ask(v, Side::Sell);
        assert!(x.trade(TradeRequest { client_id: Some("b123456789d770".into()), ..ask() }).await.is_err(), "{v}: без справочника ордера нет");
        assert!(bench::orders(&e, v).is_empty(), "{v}");
        let (req, _) = x.prepare_order(ask()).await.unwrap_or_else(|e| panic!("{v}: {e:?}"));
        assert!(x.trade(req).await.is_err(), "{v}");
        assert_eq!(bench::orders(&e, v).len(), 1, "{v}");
        assert!(x.trade(ask()).await.is_err(), "{v}");
        assert!(bench::orders(&e, v).len() > 2, "{v}: обычная продажа ставит второй ордер, как раньше");
    }
}

/// То же у KuCoin и Poloniex: новую цену даёт стакан потока.
#[tokio::test]
async fn one_id_is_one_order_with_book() {
    for v in ["kucoin", "poloniex"] {
        let s = live("one-book", v).await;
        s.e.settings.set(bench::MAX, Scope::Global, Some(json!(3)), "тест").await.unwrap();
        let _rx = s.subscribe(three(v), &["USDT", "USDC"]).await;
        let mut ready = false;
        for _ in 0..600 {
            ready = s.x.quote_snapshot(&on(v), Side::Sell).await.is_ok();
            if ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(ready, "{v}: стакана потока нет");
        s.e.srv.on(bench::case(v).place, Some(bench::refusal(v)));
        // Отклонённая цена 0,5 ниже лучшего покупателя в записи (XRP — 0,76, LINK — 7,65): есть куда поднять.
        let ask = || TradeRequest { worst_price: OwnPx::for_test(Decimal::new(5, 1)), ..s.ask(&on(v), Side::Sell) };
        let (req, _) = s.x.prepare_order(ask()).await.unwrap();
        assert!(s.x.trade(req).await.is_err(), "{v}");
        assert_eq!(s.orders().len(), 1, "{v}");
        assert!(s.x.trade(ask()).await.is_err(), "{v}");
        assert!(s.orders().len() > 2, "{v}: обычная продажа ставит второй ордер, как раньше: {:?}", s.orders());
    }
}

/// Poloniex просит уменьшить объём: обычная продажа ставит половину (решение 686), ордер со своим ID — один, целиком.
#[tokio::test]
async fn one_id_is_not_divided() {
    let e = bench::env("770-cut", "poloniex", None, Some(3)).await;
    let no = json!({"code": 21356, "message": "Order size would cause too much price movement. Reduce order size."});
    e.srv.on(bench::case("poloniex").place, Some((400, no)));
    let x = bench::venue(&e, "poloniex");
    let ask = || bench::ask("poloniex", Side::Sell);
    let (req, _) = x.prepare_order(ask()).await.unwrap();
    assert!(x.trade(req).await.is_err());
    assert_eq!(bench::orders(&e, "poloniex").len(), 1);
    assert!(x.trade(ask()).await.is_err());
    assert!(bench::orders(&e, "poloniex").len() > 2, "обычная продажа делится, как раньше");
}

/// Ответ на ордер потерян: второго ордера адаптер не ставит. Процесс перезапущен: новый адаптер находит ордер по записи prepare_order, а не по ошибке trade.
#[tokio::test]
async fn lost_order_is_found_by_saved_record() {
    for v in MULTI {
        let s = shop("saved", v).await;
        replies::lose(&s.e, v);
        let (mut req, mut saved) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        req.client_id = saved.client_id.as_deref().map(other_id);
        saved.client_id = req.client_id.clone();
        let e = s.x.trade(req.clone()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{v}: {}", e.message);
        assert_eq!(s.orders().len(), 1, "{v}: второго ордера нет");
        assert!(s.orders()[0].contains(saved.client_id.as_deref().unwrap()), "{v}: {}", s.orders()[0]);
        assert_eq!(e.pending.unwrap().client_id, saved.client_id, "{v}");
        replies::known(&s.e, v, "USDT", saved.client_id.as_deref().unwrap());
        let next = bench::venue(&s.e, v);
        // Справочник нового процесса: его прочтёт подписка, здесь — подготовка другого ордера.
        next.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        let r = next.resolve_trade(req, &saved).await.unwrap_or_else(|e| panic!("{v}: {}", e.message)).expect(v);
        assert_eq!((r.status, r.venue_ref.as_str()), (TradeStatus::Filled, replies::fact("USDT").id), "{v}");
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}

/// Срок справочника истёк между записью ID и ордером: ордер обмена уходит сразу, обычный перечитывает справочник, как раньше. Пары в памяти нет — отказ без
/// единого запроса.
#[tokio::test]
async fn expired_listing_does_not_delay_the_order() {
    for v in MULTI {
        let s = shop("expired", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        expire(&s).await;
        let n = s.e.srv.frames().len();
        let _ = s.x.trade(req.clone()).await;
        assert!(since(&s, n)[0].starts_with(bench::case(v).place), "{v}: {}", since(&s, n)[0]);
        let n = s.e.srv.frames().len();
        let _ = s.x.trade(s.ask(&on(v), Side::Buy)).await;
        // Binance вместе со справочником читает счёт — порядок запросов до ордера не важен.
        let usual = since(&s, n);
        let first = |start: &str| usual.iter().position(|l| l.starts_with(start));
        assert!(first(listing_path(v)).is_some_and(|at| Some(at) < first(bench::case(v).place)), "{v}, обычный: {usual:?}");
        let n = s.e.srv.frames().len();
        assert!(bench::venue(&s.e, v).trade(req).await.is_err(), "{v}");
        assert!(since(&s, n).is_empty(), "{v}: {:?}", since(&s, n));
    }
}

/// По нынешним правилам пары ушло бы не то количество, что записано с ID: ордера нет. Обычный ордер округляется, как раньше.
#[tokio::test]
async fn other_quantity_is_not_sent() {
    for v in MULTI {
        let s = shop("quantity", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        let qty = req.qty + Decimal::new(123, 12);
        let e = s.x.trade(TradeRequest { qty, ..req.clone() }).await.unwrap_err();
        assert!(e.code == ErrorCode::OrderRejected && e.unsent && e.message.contains("ордер не отправлен"), "{v}: {e:?}");
        assert!(s.orders().is_empty(), "{v}");
        let _ = s.x.trade(TradeRequest { qty, client_id: None, ..req }).await;
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}

/// Биржа сменила шаг количества между записью ID и ордером, справочник за это время перечитан: ордера нет.
#[tokio::test]
async fn changed_step_stops_the_order() {
    let v = "gate";
    let s = shop("step", v).await;
    let ask = || TradeRequest { qty: Decimal::new(1005, 1), ..s.ask(&on(v), Side::Buy) };
    let (req, _) = s.x.prepare_order(ask()).await.unwrap();
    assert_eq!(req.qty, Decimal::new(1005, 1));
    let mut coarse = row(v, coin(v), "USDT");
    coarse["amount_precision"] = json!(0);
    listing(&s.e, v, vec![coarse, row(v, coin(v), "USDC"), swap_row(v)]);
    expire(&s).await;
    let (other, _) = s.x.prepare_order(ask()).await.unwrap();
    assert_eq!(other.qty, Decimal::ONE_HUNDRED);
    let e = s.x.trade(req).await.unwrap_err();
    assert!(e.code == ErrorCode::OrderRejected && e.message.contains("100.5"), "{e:?}");
    assert!(s.orders().is_empty());
}

/// Основную валюту сменили между записью ID и ордером: справочник чужой — отказ без единого запроса. Обычный ордер перечитывает его, как раньше.
#[tokio::test]
async fn changed_main_currency_stops_the_order() {
    for v in MULTI {
        let s = shop("main", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        s.set("venue.quote_asset", json!("USDC")).await;
        let n = s.e.srv.frames().len();
        let e = s.x.trade(req.clone()).await.unwrap_err();
        assert_eq!((e.code, e.unsent), (ErrorCode::StaleData, true), "{v}: {e:?}");
        assert!(since(&s, n).is_empty(), "{v}: {:?}", since(&s, n));
        let _ = s.x.trade(TradeRequest { client_id: None, ..req }).await;
        assert!(since(&s, n).iter().any(|l| l.starts_with(listing_path(v))), "{v}, обычный: {:?}", since(&s, n));
    }
}

/// Подготовка с уже заданным ID (повтор тем же ID, проект 6.6): ID прежний, количество — по шагу пары, ордера нет.
#[tokio::test]
async fn prepare_keeps_given_id() {
    for v in MULTI {
        let s = shop("given", v).await;
        let (first, _) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        let id = other_id(first.client_id.as_deref().unwrap());
        let qty = first.qty + Decimal::new(123, 12);
        let (req, saved) = s.x.prepare_order(TradeRequest { qty, client_id: Some(id.clone()), ..first.clone() }).await.unwrap();
        assert_eq!((req.client_id.as_deref(), saved.client_id.as_deref()), (Some(id.as_str()), Some(id.as_str())), "{v}");
        assert_eq!((req.qty, saved.sent_qty), (first.qty, Some(first.qty)), "{v}");
        assert!(s.orders().is_empty(), "{v}");
    }
}

/// Рыночная продажа с ID от ядра: отказ без единого запроса. Без него — прежняя рыночная продажа.
#[tokio::test]
async fn market_sale_refuses_own_id() {
    for v in MULTI {
        let s = shop("market", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        let n = s.e.srv.frames().len();
        let e = s.x.trade_market_sell(req.clone()).await.unwrap_err();
        assert_eq!((e.code, e.unsent), (ErrorCode::NotApplicable, true), "{v}: {e:?}");
        assert!(since(&s, n).is_empty(), "{v}: {:?}", since(&s, n));
        let _ = s.x.trade_market_sell(TradeRequest { client_id: None, ..req }).await;
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}

/// Настройка пропала между записью ID и ордером: ордер обмена помечен «не отправлялся», у обычного та же ошибка — без метки, как раньше. Отказ самой биржи и
/// потерянный ответ метки не несут.
#[tokio::test]
async fn refusal_before_sending_is_marked() {
    for v in MULTI {
        let s = shop("unsent", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        let usual = TradeRequest { client_id: None, ..req.clone() };
        s.e.settings.set("venue.order_final_wait_ms", Scope::Venue(v.into()), None, "тест").await.unwrap();
        let (own, other) = (s.x.trade(req.clone()).await.unwrap_err(), s.x.trade(usual).await.unwrap_err());
        assert_eq!((own.code, own.unsent), (ErrorCode::NotConfigured, true), "{v}: {own:?}");
        assert_eq!((other.code, other.unsent), (ErrorCode::NotConfigured, false), "{v}: {other:?}");
        assert!(s.orders().is_empty(), "{v}");
        s.set("venue.order_final_wait_ms", json!(20)).await;
        if v != "kraken" {
            s.e.srv.on(bench::case(v).place, Some(bench::refusal(v)));
            let e = s.x.trade(req.clone()).await.unwrap_err();
            assert!(!e.unsent, "{v}: {e:?}");
        }
        replies::lose(&s.e, v);
        let e = s.x.trade(req).await.unwrap_err();
        assert_eq!((e.code, e.unsent), (ErrorCode::OutcomeUnknown, false), "{v}: {e:?}");
    }
}

/// Номер ордера ядро узнаёт сразу после ответа на постановку — раньше запросов состояния. Состояние так и не прочитано — номер всё равно сказан. Без метки
/// ордер идёт как раньше.
#[tokio::test]
async fn order_number_is_told_at_once() {
    use std::sync::{Arc, Mutex};
    for v in MULTI {
        let s = shop("mark", v).await;
        replies::accept(&s.e, v);
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        let told: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let (to, srv) = (told.clone(), s.e.srv.clone());
        let tell = move |id: &str| to.lock().unwrap().push((id.to_string(), srv.frames().last().unwrap().0.clone()));
        let r = arb::gateway::order_mark::scope(Arc::new(tell), s.x.trade(req.clone())).await.unwrap_or_else(|e| panic!("{v}: {}", e.message));
        assert_eq!(r.status, TradeStatus::Filled, "{v}");
        let seen = told.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "{v}: {seen:?}");
        assert_eq!(seen[0].0, replies::fact("USDT").id, "{v}");
        assert!(seen[0].1.starts_with(bench::case(v).place.trim_end()), "{v}: сначала — {}", seen[0].1);
        let r = s.x.trade(TradeRequest { client_id: None, ..req }).await.unwrap_or_else(|e| panic!("{v}: {}", e.message));
        assert_eq!((r.status, told.lock().unwrap().len()), (TradeStatus::Filled, 1), "{v}");
    }
}

/// Bybit: повтор с прежним ID (проект 6.6) тоже спрашивает предел цены до записи; сам ордер — нет.
#[tokio::test]
async fn repeated_preparation_asks_price_limit() {
    let s = shop("again", "bybit").await;
    s.set("venue.price_limit_check", json!(true)).await;
    let limit = "GET /v5/market/price-limit";
    let edge = json!({"symbol": "ADAUSDT", "buyLmt": "9", "sellLmt": "0.1", "ts": "1"});
    s.e.srv.on(limit, Some((200, json!({"retCode": 0, "retMsg": "OK", "result": edge, "time": 1}))));
    let (first, _) = s.x.prepare_order(s.ask(&on("bybit"), Side::Buy)).await.unwrap();
    let (again, _) = s.x.prepare_order(first.clone()).await.unwrap();
    assert_eq!((again.client_id, s.e.srv.hits(limit)), (first.client_id.clone(), 2));
    let _ = s.x.trade(first.clone()).await;
    assert_eq!((s.e.srv.hits(limit), s.orders().len()), (2, 1));
    // Предел стал ниже цены: повтор остановлен подготовкой.
    let low = json!({"symbol": "ADAUSDT", "buyLmt": "0.5", "sellLmt": "0.1", "ts": "1"});
    s.e.srv.on(limit, Some((200, json!({"retCode": 0, "retMsg": "OK", "result": low, "time": 1}))));
    assert_eq!(s.x.prepare_order(first).await.unwrap_err().code, ErrorCode::OrderRejected);
}

/// Биржа ответила на ордер неясно: сбой на её стороне с любым кодом в теле, у Binance ещё четыре кода без сбоя. Ордер обмена — «исход неизвестен» с «чем найти».
#[tokio::test]
async fn unclear_answer_is_unknown() {
    for v in MULTI {
        let s = shop("unclear", v).await;
        let (req, saved) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        let mut unclear = vec![];
        if v != "kraken" {
            unclear.push((503, bench::refusal(v).1));
        }
        unclear.push((500, json!({})));
        if v == "kraken" {
            unclear.push((503, json!({"error": ["EOrder:Insufficient funds"]})));
        }
        if v == "binance" {
            unclear.extend([-1000, -1001, -1008, -1016].map(|c| (400, json!({"code": c, "msg": "unclear"}))));
        }
        for no in unclear {
            s.e.srv.on(bench::case(v).place, Some(no.clone()));
            let n = s.orders().len();
            let e = s.x.trade(req.clone()).await.unwrap_err();
            assert_eq!((e.code, e.unsent), (ErrorCode::OutcomeUnknown, false), "{v} {no:?}: {e:?}");
            assert_eq!(e.pending.unwrap().client_id, saved.client_id, "{v} {no:?}");
            assert_eq!(s.orders().len(), n + 1, "{v}: второго ордера нет");
        }
        // Отказ по существу остаётся отказом.
        if !["kraken", "gate"].contains(&v) {
            s.e.srv.on(bench::case(v).place, Some(bench::refusal(v)));
            let e = s.x.trade(req.clone()).await.unwrap_err();
            assert!(e.code != ErrorCode::OutcomeUnknown && !e.unsent, "{v}: {e:?}");
        }
    }
}

/// Соединение не установлено ни с одним адресом — ордер обмена не ушёл; у обычного та же ошибка без метки. Первый адрес принял запрос и не ответил, а резервный
/// недоступен — исход неизвестен.
#[tokio::test]
async fn no_connection_means_not_sent() {
    const DEAD: &str = "http://127.0.0.1:1";
    for v in MULTI {
        let s = shop("dead", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        let usual = TradeRequest { client_id: None, ..req.clone() };
        let live = s.e.settings.text("venue.rest_url", arb::settings::read::At { venue: Some(v), coin: None }).unwrap();
        s.set("venue.rest_url", json!(DEAD)).await;
        let (own, other) = (s.x.trade(req.clone()).await.unwrap_err(), s.x.trade(usual).await.unwrap_err());
        assert_eq!((own.code, own.unsent), (ErrorCode::Unreachable, true), "{v}: {own:?}");
        assert_eq!((other.code, other.unsent), (ErrorCode::Unreachable, false), "{v}: {other:?}");
        assert_eq!(own.message, other.message, "{v}");
        s.set("venue.rest_url", json!(live)).await;
        s.set("venue.rest_fallback_url", json!(DEAD)).await;
        replies::lose(&s.e, v);
        let e = s.x.trade(req).await.unwrap_err();
        assert_eq!((e.code, e.unsent), (ErrorCode::OutcomeUnknown, false), "{v}: {e:?}");
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}

/// Правила пары отказали уже при постановке — биржу не спросили: метка у ордера обмена, у обычного её нет.
#[tokio::test]
async fn rules_refuse_before_sending() {
    for v in MULTI {
        let s = shop("rules", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        let bad = TradeRequest { worst_price: OwnPx::for_test(Decimal::ZERO), ..req };
        let e = s.x.trade(bad.clone()).await.unwrap_err();
        assert!(e.unsent, "{v}: {e:?}");
        let e = s.x.trade(TradeRequest { client_id: None, ..bad }).await.unwrap_err();
        assert!(!e.unsent, "{v}: {e:?}");
        assert!(s.orders().is_empty(), "{v}");
    }
}

/// Запись шага в базу перед отправкой (settlement_intent) не прошла: ордер не ушёл. У бирж без неё ордер уходит.
#[tokio::test]
async fn failed_record_before_sending_is_marked() {
    use arb::gateway::settlement_intent::{Request, scope};
    let mut seen = vec![];
    for v in MULTI {
        let s = shop("intent", v).await;
        replies::lose(&s.e, v);
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        // Запись с этим ключом уже есть, и она не читается.
        s.e.db.ledger().write(|c| c.execute("INSERT INTO core_state(kind,id,body,updated_at) VALUES('settlement_action','k770','{','')", [])).await.unwrap();
        for own in [true, false] {
            let r = if own { req.clone() } else { TradeRequest { client_id: None, ..req.clone() } };
            let n = s.orders().len();
            let e = scope(&s.e.db, "k770", Request::Order(Box::new(r.clone())), s.x.trade(r)).await.unwrap_err();
            if s.orders().len() == n {
                assert_eq!((e.code, e.unsent), (ErrorCode::Internal, own), "{v}: {e:?}");
                seen.push(v);
            }
        }
    }
    seen.dedup();
    assert_eq!(seen, ["kucoin", "bingx", "gate", "bybit", "bitget", "xt"]);
}

/// Kraken читает монету комиссии до постановки: не задана — ордер обмена помечен «не отправлялся».
#[tokio::test]
async fn kraken_without_currency_is_not_sent() {
    use arb::venues::kraken::{order_rules::Prepared, symbols::Symbols, trade};
    let s = shop("quote", "kraken").await;
    let (req, saved) = s.x.prepare_order(s.ask(&on("kraken"), Side::Sell)).await.unwrap();
    s.e.settings.set("venue.quote_asset", Scope::Venue("kraken".into()), None, "тест").await.unwrap();
    let ctx = ctx_619!(kraken, s.e, lane);
    for own in [true, false] {
        let ready = Prepared { symbol: saved.symbol.clone().unwrap(), qty: req.qty, price: Decimal::ONE, cl_ord_id: "a770".into(), form: vec![] };
        let r = TradeRequest { client_id: req.client_id.clone().filter(|_| own), ..req.clone() };
        let e = trade::trade(&ctx, &Symbols::default(), r, Some(ready)).await.unwrap_err();
        assert_eq!((e.code, e.unsent), (ErrorCode::NotConfigured, own), "{e:?}");
    }
    assert!(s.orders().is_empty());
}

/// Ответ на постановку потерян, ордер на бирже есть: адаптер находит его сам и говорит номер. BingX сам не ищет — номера нет, ищет ядро.
#[tokio::test]
async fn number_of_found_order_is_told() {
    use std::sync::{Arc, Mutex};
    for v in MULTI {
        let s = shop("found", v).await;
        replies::lose(&s.e, v);
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        replies::known(&s.e, v, "USDT", req.client_id.as_deref().unwrap());
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let to = told.clone();
        let r = arb::gateway::order_mark::scope(Arc::new(move |id: &str| to.lock().unwrap().push(id.into())), s.x.trade(req)).await;
        let want: Vec<String> = if v == "bingx" { vec![] } else { vec![replies::fact("USDT").id.into()] };
        assert_eq!((r.is_ok(), told.lock().unwrap().clone()), (v != "bingx", want), "{v}");
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}

/// Ответ биржи на ордер с этим кодом отказа.
fn coded(v: &str, code: &str) -> (u16, serde_json::Value) {
    let n = code.parse::<i64>().unwrap_or_default();
    match v {
        "binance" | "mexc" => (400, json!({"code": n, "msg": "refused"})),
        "bybit" => (200, json!({"retCode": n, "retMsg": "refused", "result": {}, "time": 1})),
        "okx" => (200, json!({"code": "1", "msg": "", "data": [{"ordId": "", "clOrdId": "x", "sCode": code, "sMsg": "refused"}]})),
        "htx" => (200, json!({"status": "error", "err-code": code, "err-msg": "refused", "data": null})),
        "bitget" => (400, json!({"code": code, "msg": "refused", "data": null})),
        "poloniex" => (400, json!({"code": n, "message": "refused"})),
        "kucoin" => (200, json!({"code": code, "msg": "refused"})),
        "bingx" => (200, json!({"code": n, "msg": "refused", "data": {}})),
        "gate" => (400, json!({"label": code, "message": "refused"})),
        "kraken" => (200, json!({"error": [code]})),
        "phemex" => (200, json!({"code": n, "msg": "refused", "data": null})),
        _ => (200, json!({"rc": 1, "mc": code, "ma": [], "result": null})),
    }
}

/// Отказ ордера обмена — только названный код: новый ID после него безопасен. Незнакомый код и дубль, которого from_code не выделяет, — «исход неизвестен» с «чем
/// найти». У обычного ордера те же ответы — прежний отказ.
#[tokio::test]
async fn only_named_code_is_a_refusal() {
    for v in MULTI {
        let (known, unknown): (&[&str], &[&str]) = match v {
            "binance" => (&["-2010", "-1013", "-1021", "-1100", "-1199"], &["-1099", "-1200", "-987654"]),
            "bybit" => (&["10002", "-1", "170033", "170136", "170381", "170134", "110003", "10029", "170210"], &["100021", "987654", "429", "170149", "10014", "110079"]),
            "okx" => (&["51001", "51020", "51121", "50102"], &["510200", "98765"]),
            "htx" => (&["order-value-min-error", "order-disabled"], &["order-disabled-x", "made-up"]),
            "bitget" => (&["43008", "43012", "50020", "45002", "43006", "43010", "45110", "43028", "42016", "50047"], &["98765", "00001", "45034", "50060", "40010", "45001"]),
            "poloniex" => (&["21322", "21336", "21354", "21356"], &["213561", "98765"]),
            "mexc" => (&["700003", "10073", "11444", "30002", "30029", "10102", "30014", "30041", "700008"], &["987654", "730000", "30010", "30025"]),
            "kucoin" => (&["400002", "102429", "102435", "102434", "200003", "900001", "400200", "400100"], &["987654", "400800", "102425"]),
            "bingx" => (&["100202", "100441", "100421", "100490", "101402", "100400"], &["987654", "100204", "100503", "100404"]),
            "gate" => (&["AMOUNT_TOO_LITTLE", "INVALID_CURRENCY_PAIR", "REQUEST_EXPIRED"], &["ORDER_EXISTS", "REPEATED_CREATION", "DUPLICATE_REQUEST", "MADE_UP"]),
            "kraken" => (
                &["EGeneral:Invalid arguments:volume", "EAPI:Invalid nonce", "EOrder:Insufficient funds", "EOrder:Order minimum not met", "EOrder:Cost minimum not met",
                  "EOrder:Tick size check failed", "EOrder:Invalid price", "EService:Market in cancel_only mode", "EService:Market in post_only mode"],
                &["EMade:Up", "EService:Unavailable", "EGeneral:Internal error", "EService:Deadline elapsed"],
            ),
            "phemex" => (&["11053", "11056", "11115"], &["10001", "11033", "19999", "98765"]),
            _ => (&["AUTH_105", "ORDER_001", "ORDER_003", "ORDER_008"], &["ORDER_0081", "ORDER_004", "MADE_UP"]),
        };
        let s = shop("named", v).await;
        let (req, saved) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        for (code, firm) in known.iter().map(|c| (c, true)).chain(unknown.iter().map(|c| (c, false))) {
            s.e.srv.on(bench::case(v).place, Some(coded(v, code)));
            let e = s.x.trade(req.clone()).await.unwrap_err();
            assert_eq!((e.code != ErrorCode::OutcomeUnknown, e.unsent), (firm, false), "{v} {code}: {e:?}");
            assert_eq!(e.pending.as_ref().map(|p| &p.client_id), (!firm).then_some(&saved.client_id), "{v} {code}");
            // «Мало денег» — свой исход обмена: от него зависит, какого события ждать.
            if v == "bitget" && ["43012", "50020", "45002"].contains(code) {
                assert_eq!(e.code, ErrorCode::InsufficientBalance, "{code}");
            }
            let e = s.x.trade(TradeRequest { client_id: None, ..req.clone() }).await.unwrap_err();
            let lost = v == "kraken" && ["Unavailable", "Internal", "Deadline"].iter().any(|x| code.contains(x));
            assert_eq!(e.code == ErrorCode::OutcomeUnknown, lost, "{v} {code}, обычный: {e:?}");
            // Отказ биржи «ушедшим в сеть» ордером не бывает: sell_for.rs refused узнаёт его у каждой биржи.
            assert!(!arb::core::op_error::OpError::from(&e).sent, "{v} {code}: {e:?}");
            if v == "bitget" && *code == "43012" {
                assert_eq!(e.code, ErrorCode::OrderRejected, "обычный ордер — как раньше");
            }
        }
    }
    // Несколько ошибок в одном ответе: одна незнакомая — уже не отказ.
    let s = shop("named-two", "kraken").await;
    let (req, _) = s.x.prepare_order(s.ask(&on("kraken"), Side::Buy)).await.unwrap();
    for list in [["EAPI:Invalid nonce", "EMade:Up"], ["EOrder:Insufficient funds", "EService:Deadline elapsed"]] {
        s.e.srv.on(bench::case("kraken").place, Some((200, json!({"error": list}))));
        assert_eq!(s.x.trade(req.clone()).await.unwrap_err().code, ErrorCode::OutcomeUnknown, "{list:?}");
    }
    // Phemex называет отказ и внутри принятого ответа: незнакомый код там — тоже «исход неизвестен», и чем найти ордер — в ошибке.
    let s = shop("named-biz", "phemex").await;
    let (req, saved) = s.x.prepare_order(s.ask(&on("phemex"), Side::Buy)).await.unwrap();
    for (biz, code) in [(98765, ErrorCode::OutcomeUnknown), (11001, ErrorCode::InsufficientBalance)] {
        let body = json!({"code": 0, "msg": "", "data": {"bizError": biz, "ordStatus": "Rejected", "orderID": ""}});
        s.e.srv.on(bench::case("phemex").place, Some((200, body)));
        let e = s.x.trade(req.clone()).await.unwrap_err();
        assert_eq!(e.code, code, "{biz}: {e:?}");
        assert_eq!(e.pending.map(|p| p.client_id), (code == ErrorCode::OutcomeUnknown).then_some(saved.client_id.clone()), "{biz}");
    }
}

/// BingX: 100400 на вопрос об ордере — и «нет такого», и «прошло 2 часа», и «неверный параметр». Ни он, ни 100404 исхода не решают: это не «ордера нет» и не отказ —
/// ядро спросит ещё, а доказать отсутствие ордера BingX не может.
#[tokio::test]
async fn bingx_answer_about_an_order_is_not_a_refusal() {
    let s = shop("asked", "bingx").await;
    let (req, saved) = s.x.prepare_order(s.ask(&on("bingx"), Side::Buy)).await.unwrap();
    for code in ["100400", "100404"] {
        s.e.srv.on("/openApi/spot/v1/trade/query", Some(coded("bingx", code)));
        let e = s.x.resolve_trade(req.clone(), &saved).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::BadResponse, "{code}: {e:?}");
        assert!(!arb::core::outcome_resolve::definitive(&e), "{code}");
        assert_eq!(s.x.find_order(&saved, chrono::Utc::now()).await.unwrap_err().code, ErrorCode::NotApplicable, "{code}");
    }
}

/// Пара на этой бирже нашему счёту не торгуется (нет права, закрыта, снята): обычная продажа получает отказ ордера, а не «исход неизвестен» и не «ушёл», — по нему продажу ведут в другой паре
/// (core/sell_for.rs refused). Коды — из документации бирж (errors.rs).
#[tokio::test]
async fn forbidden_pair_is_a_refusal_of_the_order() {
    for (v, code) in [
        ("bingx", "101402"),
        ("kucoin", "400200"),
        ("kucoin", "900001"),
        ("mexc", "30041"),
        ("bybit", "170157"),
        ("okx", "51001"),
        ("gate", "INVALID_CURRENCY_PAIR"),
        ("htx", "order-disabled"),
        ("kraken", "EService:Market in cancel_only mode"),
        ("binance", "-1013"),
        ("bitget", "43010"),
        ("poloniex", "21354"),
        ("phemex", "11115"),
        ("xt", "ORDER_001"),
    ] {
        let s = shop("forbidden", v).await;
        s.e.srv.on(bench::case(v).place, Some(coded(v, code)));
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        let e = arb::core::op_error::OpError::from(&s.x.trade(TradeRequest { client_id: None, ..req }).await.unwrap_err());
        assert_eq!((e.code, e.sent), (Some(ErrorCode::OrderRejected), false), "{v} {code}: {}", e.message);
    }
}
