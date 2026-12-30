//! Файл: tests/multicur_order_id_770.rs
//! Что проверяет: решение 770, П2.4 (проект 6.3, 6.6) — ордер со своим ID от ядра у 13 бирж: ID в ордере тот же, что в «чем найти» до отправки; с одним ID — один
//! ордер; ответ «такой ID уже есть» — не отказ; срок у ордера обмена Kraken и Gate; обычный ордер — прежний; сроки доказательства «ордера не было».
//! Настоящие адаптеры ходят в локальный сервер, ответы бирж составлены по документации (ссылки — errors.rs биржи).
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::core::types::{Asset, Side, TradeRequest, VenueId, WithdrawRequest};
use arb::gateway::errors::ErrorCode;
use arb::gateway::order_proof::OrderProof;
use arb::settings::value::Scope;
use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, Shop, coin, named, pair, shop, swap, three, wire};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const GATE_TIME: &str = "x-gate-exptime";

async fn open(test: &str, v: &'static str) -> Shop {
    let s = shop(test, v).await;
    let _ = s.subscribe(three(v), &["USDT", "USDC"]).await;
    s
}

fn swap_ask(s: &Shop) -> TradeRequest {
    s.ask(&swap(s.v), Side::Buy)
}

/// Готовый запрос обмена: ID и количество — те же, что в «чем найти»; ордера ещё нет. Потом ордер уходит ровно с этим ID.
#[tokio::test]
async fn own_id_is_saved_before_the_order() {
    for v in MULTI {
        let s = open("own-id", v).await;
        let (req, found) = s.x.prepare_order(swap_ask(&s)).await.unwrap_or_else(|e| panic!("{v}: {e:?}"));
        assert!(s.orders().is_empty(), "{v}: ордера ещё нет");
        let id = found.client_id.clone().unwrap();
        assert_eq!((&req.client_id, Some(req.qty), &found.cash), (&found.client_id, found.sent_qty, &req.cash), "{v}");
        assert!(found.symbol.is_some(), "{v}");
        let _ = s.x.trade(req.clone()).await;
        let sent = s.orders();
        assert_eq!(sent.len(), 1, "{v}: {sent:?}");
        assert!(sent[0].contains(&id), "{v}: {id} нет в {}", sent[0]);
        // Обычный ордер — со своим ID, каждый раз новым.
        let _ = s.x.trade(swap_ask(&s)).await;
        assert!(!s.orders()[1].contains(&id), "{v}: {}", s.orders()[1]);
    }
}

/// Ордер обмена и обычный — один и тот же запрос: заголовки, поля, вид и длина ID. Разница одна — срок: у Kraken поле deadline, у Gate заголовок. Обычный
/// ордер прежней сборки сверяет tests/multicur_order_bytes_770.rs.
#[tokio::test]
async fn swap_order_has_deadline() {
    for v in MULTI {
        let s = open("deadline", v).await;
        let (req, _) = s.x.prepare_order(swap_ask(&s)).await.unwrap();
        let from = chrono::Utc::now().timestamp();
        let _ = s.x.trade(req).await;
        let _ = s.x.trade(swap_ask(&s)).await;
        let sent = s.orders();
        let timed: Vec<bool> = sent.iter().map(|o| o.contains("deadline=")).collect();
        assert_eq!(timed, [v == "kraken", false], "{v}: {sent:?}");
        let place = bench::case(v).place;
        let heads = s.e.srv.heads(place, GATE_TIME);
        assert_eq!(heads.iter().map(Option::is_some).collect::<Vec<_>>(), [v == "gate", false], "{v}");
        let left = |t: i64| (30..=60).contains(&(t - from));
        if let Some(ms) = &heads[0] {
            assert!(left(ms.parse::<i64>().unwrap() / 1000), "{ms}");
        }
        if v == "kraken" {
            let at = sent[0].split("deadline=").nth(1).unwrap().split(['&', ' ']).next().unwrap().replace("%3A", ":");
            assert!(left(chrono::DateTime::parse_from_rfc3339(&at).unwrap().timestamp()), "{at}");
        }
        let all: Vec<String> = s.e.srv.frames().into_iter().filter(|(h, b)| format!("{} {b}", h.lines().next().unwrap()).starts_with(place)).map(|(h, b)| wire::frame(&h, &b)).collect();
        let same = |text: &str| -> String {
            let lines = text.lines().filter(|l| !l.starts_with(GATE_TIME) && (v != "kraken" || !l.starts_with("content-length")));
            lines.map(|l| l.split("&deadline=").next().unwrap()).collect::<Vec<_>>().join("\n")
        };
        assert_eq!(all.len(), 2, "{v}");
        assert_eq!(same(&all[0]), all[1].lines().filter(|l| v != "kraken" || !l.starts_with("content-length")).collect::<Vec<_>>().join("\n"), "{v}");
    }
}

/// Отказ «такой свой ID уже есть».
fn duplicate(v: &str) -> Option<(u16, Value)> {
    Some(match v {
        "binance" => (400, json!({"code": -2010, "msg": "Duplicate order sent."})),
        "bybit" => (200, json!({"retCode": 170141, "retMsg": "Duplicate clientOrderId", "result": {}, "time": 1})),
        "kucoin" => (200, json!({"code": "102426", "msg": "Duplicate user-defined unique order ID"})),
        "phemex" => (200, json!({"code": 11085, "msg": "TE_CL_ORD_ID_DUPLICATE", "data": null})),
        "poloniex" => (400, json!({"code": 21312, "message": "Client orderId already exists"})),
        "okx" => (200, json!({"code": "1", "msg": "", "data": [{"ordId": "", "clOrdId": "x", "sCode": "51016", "sMsg": "Client order ID already exists."}]})),
        "bitget" => (400, json!({"code": "43118", "msg": "clientOrderId duplicate", "data": null})),
        "htx" => (200, json!({"status": "error", "err-code": "invalid-client-order-id", "err-msg": "duplicate", "data": null})),
        _ => return None,
    })
}

/// Обмен узнаёт, что ордер с этим ID уже есть; у обычного ордера тот же ответ — прежний отказ.
#[tokio::test]
async fn duplicate_code_means_exists() {
    let mut seen = 0;
    for v in MULTI {
        let Some(no) = duplicate(v) else { continue };
        seen += 1;
        let s = open("duplicate", v).await;
        s.e.srv.on(bench::case(v).place, Some(no));
        let (req, _) = s.x.prepare_order(swap_ask(&s)).await.unwrap();
        let e = s.x.trade(req).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::DuplicateOrderId, "{v}: {e:?}");
        let e = s.x.trade(swap_ask(&s)).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::OrderRejected, "{v}: {e:?}");
        assert_eq!(s.orders().len(), 2, "{v}");
    }
    assert_eq!(seen, 8);
}

/// Отказ по цене: обычная продажа ставит второй ордер внутри предела (решение 688), ордер со своим ID — один.
#[tokio::test]
async fn one_id_is_one_order() {
    for v in bench::ALL.into_iter().filter(|v| *v != "coinex") {
        let e = bench::env("770-one", v, None, Some(3)).await;
        let place = bench::case(v).place;
        e.srv.on(place, Some(bench::refusal(v)));
        let req = TradeRequest { client_id: Some("b123456789d770".into()), ..bench::ask(v, Side::Sell) };
        assert!(bench::venue(&e, v).trade(req).await.is_err(), "{v}");
        assert_eq!(bench::orders(&e, v).len(), 1, "{v}");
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
    assert!(x.trade(TradeRequest { client_id: Some("17986000000000001".into()), ..ask() }).await.is_err());
    assert_eq!(bench::orders(&e, "poloniex").len(), 1);
    assert!(x.trade(ask()).await.is_err());
    assert!(bench::orders(&e, "poloniex").len() > 2, "обычная продажа делится, как раньше");
}

/// Перед записью ID биржу спрашивают только Bybit (предел цены) и HTX (номер счёта). Не ответила — ошибка, ордера нет.
#[tokio::test]
async fn prepare_failure_leaves_ready() {
    for (v, path) in [("bybit", "GET /v5/market/price-limit"), ("htx", "GET /v1/account/accounts")] {
        let s = open("prepare", v).await;
        if v == "bybit" {
            s.set("venue.price_limit_check", json!(true)).await;
        }
        s.e.srv.on(path, Some((500, json!({}))));
        let e = s.x.prepare_order(swap_ask(&s)).await.err().unwrap_or_else(|| panic!("{v}: подготовлено без ответа {path}"));
        assert_ne!(e.code, ErrorCode::OutcomeUnknown, "{v}: {e:?}");
        assert!(s.orders().is_empty() && s.e.srv.hits(path) > 0, "{v}");
    }
}

/// Между записью ID и ордером запросов нет: первый запрос trade — сам ордер, у пары обмена и у монеты. Предел цены Bybit спрашивает подготовка; обычный ордер
/// спрашивает его сам, как раньше. Подписки нет, поэтому фоновых кругов (ставки, справочник) на стенде нет и любой лишний запрос — от trade. Без подписки
/// адаптер держит только пары к основной валюте: у Poloniex пара обмена обратная, USDT_USDC, поэтому основная там USDC.
#[tokio::test]
async fn prepared_order_asks_nothing_more() {
    for v in MULTI {
        let s = shop("asks", v).await;
        let (from, to) = if v == "poloniex" { ("USDT", "USDC") } else { ("USDC", "USDT") };
        s.set("venue.quote_asset", json!(to)).await;
        let limit = "GET /v5/market/price-limit";
        if v == "bybit" {
            s.set("venue.price_limit_check", json!(true)).await;
            let edge = json!({"symbol": "USDCUSDT", "buyLmt": "9", "sellLmt": "0.1", "ts": "1"});
            s.e.srv.on(limit, Some((200, json!({"retCode": 0, "retMsg": "OK", "result": edge, "time": 1}))));
        }
        for ticker in [from, coin(v)] {
            let ask = || s.ask(&pair(ticker, BASE), Side::Buy);
            let (req, _) = s.x.prepare_order(ask()).await.unwrap_or_else(|e| panic!("{v} {ticker}: {e:?}"));
            let (seen, limits) = (s.e.srv.frames().len(), s.e.srv.hits(limit));
            let _ = s.x.trade(req).await;
            let (head, body) = s.e.srv.frames()[seen].clone();
            let first = format!("{} {body}", head.lines().next().unwrap());
            assert!(first.starts_with(bench::case(v).place), "{v} {ticker}: до ордера — {first}");
            assert!(s.has(&first, ticker, to), "{v} {ticker}: {first}");
            assert_eq!(s.e.srv.hits(limit), limits, "{v} {ticker}");
            if v == "bybit" {
                let _ = s.x.trade(ask()).await;
                assert_eq!(s.e.srv.hits(limit), limits + 1, "{ticker}");
            }
        }
    }
}

/// Сроки — таблица 6.6 проекта: окно, опережение часов, память ID. Биржа, где сроки не подтверждены, — без значения.
#[tokio::test]
async fn proof_table_matches_docs() {
    for v in MULTI {
        let e = bench::env("770-proof", v, None, None).await;
        let want = match v {
            "binance" => Some((60, 60, 90 * 24)),
            "bingx" => Some((5, 5, 2)),
            // venue.recv_window_ms стенда — 5000.
            "bybit" => Some((5, 1, 24)),
            "htx" => Some((5 * 60, 5 * 60, 2)),
            "kucoin" => Some((60, 5, 48)),
            "mexc" => Some((60, 60, 7 * 24)),
            "okx" => Some((30, 30, 2)),
            // Сроки не подтверждены страницей или второго чтения ещё нет — решает человек.
            "bitget" | "gate" | "kraken" | "phemex" | "poloniex" | "xt" => None,
            _ => unreachable!("{v}"),
        };
        assert_eq!(bench::venue(&e, v).order_proof(), want.map(|(w, l, m)| OrderProof::new(w, l, m)), "{v}");
    }
}

/// Площадка без обмена (CoinEx): готовить нечего, доказать нельзя — ответы контракта по умолчанию.
#[tokio::test]
async fn venue_without_swap_refuses() {
    let e = bench::env("770-none", "coinex", None, None).await;
    let x = bench::venue(&e, "coinex");
    let no = x.prepare_order(bench::ask("coinex", Side::Buy)).await.unwrap_err();
    assert_eq!((no.code, x.order_proof()), (ErrorCode::NotApplicable, None));
    assert!(bench::orders(&e, "coinex").is_empty());
}

/// Количество готового ордера — уже по шагу пары: в базу ложится то, что уйдёт.
#[tokio::test]
async fn prepared_quantity_is_rounded() {
    let s = open("round", "gate").await;
    let on = pair(coin("gate"), named("USDC"));
    let asked = Decimal::new(100_123_456_789, 9);
    let (req, found) = s.x.prepare_order(TradeRequest { qty: asked, ..s.ask(&on, Side::Sell) }).await.unwrap();
    assert!(req.qty < asked && Some(req.qty) == found.sent_qty, "{}", req.qty);
    let _ = s.x.trade(req.clone()).await;
    assert!(s.orders()[0].contains(&format!("\"amount\":\"{}\"", req.qty.normalize())), "{}", s.orders()[0]);
}

/// ID вывода второй части возврата длиннее на два знака (проект 6.8): у каждой биржи со своим ID вывода он не длиннее её предела, а метка попытки цела. Phemex
/// и Kraken своего ID вывода не имеют, у Poloniex в нём нет номера сделки.
#[tokio::test]
async fn relay_id_fits_every_exchange() {
    let set = [
        ("venue.withdraw_wallet", json!("spot")),
        ("venue.withdraw_history_min_ms", json!(1)),
        ("venue.withdraw_wallet_type", json!(1)),
        ("venue.withdraw_account", json!("UTA")),
        ("venue.history_window_s", json!(3600)),
        ("venue.bsc_network", json!("BEP20")),
    ];
    let deal = "20261230123456789LONGCOINv2up2";
    for (v, max) in [("binance", 32), ("bingx", 99), ("bitget", 32), ("bybit", 32), ("gate", 32), ("kucoin", 20), ("mexc", 32), ("okx", 32), ("xt", 32)] {
        let e = bench::env("770-relay", v, None, None).await;
        for (k, value) in set.clone() {
            e.settings.set(k, Scope::Venue(v.into()), Some(value), "тест").await.unwrap();
        }
        // Вид строки — Get currencies OKX (venues/okx/networks_parse.rs).
        let coin = json!({"ccy": "USDT", "chain": "USDT-BEP20", "canDep": true, "canWd": true, "minDep": "1", "minWd": "1", "maxWd": "1000000", "wdTickSz": "6",
            "fee": "1", "ctAddr": "", "needTag": false, "minDepArrivalConfirm": "1", "minWdUnlockConfirm": "1"});
        e.srv.on("GET /api/v5/asset/currencies", Some((200, json!({"code": "0", "msg": "", "data": [coin]}))));
        let req = WithdrawRequest {
            venue: VenueId(v.into()),
            asset: Asset { chain: None, ticker: "USDT".into(), contract: None },
            network: "BEP20".into(),
            address: "0x7f179f0808d7c43f750d154e026c07c069ae97ba".into(),
            amount: Decimal::ONE_HUNDRED,
            deal_id: deal.into(),
        };
        let err = bench::venue(&e, v).withdraw(req).await.err().map(|e| e.message);
        let all: String = e.srv.frames().into_iter().map(|(h, b)| format!("{} {b}\n", h.lines().next().unwrap())).collect();
        let at = all.find("20261230123456789").or_else(|| all.find("2026123012")).unwrap_or_else(|| panic!("{v}: вывод не ушёл: {err:?}\n{all}"));
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let from = all[..at].rfind(|c| !word(c)).unwrap() + 1;
        let id: String = all[from..].chars().take_while(|c| word(*c)).collect();
        assert!(id.len() <= max && id[1..10].bytes().all(|b| b.is_ascii_digit()) && id.starts_with('w'), "{v}: {id}");
    }
    let id = arb::venues::htx::order_rules::client_oid('w', deal, arb::venues::htx::transfers::MAX_WITHDRAW_CID);
    assert!(id.len() <= 32 && id[1..10].bytes().all(|b| b.is_ascii_digit()), "{id}");
}
