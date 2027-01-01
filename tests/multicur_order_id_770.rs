//! Файл: tests/multicur_order_id_770.rs
//! Что проверяет: решение 770, П2.4 (проект 6.3, 6.6) — ордер со своим ID от ядра у 13 бирж: ID в ордере тот же, что в «чем найти» до отправки; ответ «такой ID уже есть» — не отказ; срок у ордера обмена Kraken и Gate; обычный ордер — прежний; сроки доказательства «ордера не было».
//! Настоящие адаптеры ходят в локальный сервер, ответы бирж составлены по документации (ссылки — errors.rs биржи).
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::core::types::{Asset, Side, TradeRequest, VenueId, WithdrawRequest};
use arb::gateway::errors::ErrorCode;
use arb::settings::value::Scope;
use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, Shop, coin, named, other_id, pair, shop, swap, three, wire};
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

/// Готовый запрос обмена: ID и количество — те же, что в «чем найти»; ордера ещё нет. Потом ордер уходит ровно с ID из запроса, каким бы он
/// ни был.
#[tokio::test]
async fn own_id_is_saved_before_the_order() {
    for v in MULTI {
        let s = open("own-id", v).await;
        let (req, found) = s.x.prepare_order(swap_ask(&s)).await.unwrap_or_else(|e| panic!("{v}: {e:?}"));
        assert!(s.orders().is_empty(), "{v}: ордера ещё нет");
        let id = found.client_id.clone().unwrap();
        assert_eq!((&req.client_id, Some(req.qty), &found.cash), (&found.client_id, found.sent_qty, &req.cash), "{v}");
        assert!(found.symbol.is_some(), "{v}");
        let own = other_id(&id);
        let _ = s.x.trade(TradeRequest { client_id: Some(own.clone()), ..req }).await;
        let sent = s.orders();
        assert_eq!(sent.len(), 1, "{v}: {sent:?}");
        assert!(sent[0].contains(&own), "{v}: {own} нет в {}", sent[0]);
        // Обычный ордер — со своим ID, каждый раз новым.
        let _ = s.x.trade(swap_ask(&s)).await;
        assert!(![&id, &own].iter().any(|x| s.orders()[1].contains(*x)), "{v}: {}", s.orders()[1]);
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

/// Отказы «такой свой ID уже есть» — все виды ответа биржи.
fn duplicate(v: &str) -> Vec<(u16, Value)> {
    let bybit = |code: i64| (200, json!({"retCode": code, "retMsg": "Duplicate clientOrderId", "result": {}, "time": 1}));
    match v {
        "binance" => vec![(400, json!({"code": -2010, "msg": "Duplicate order sent."}))],
        "bybit" => vec![bybit(170141), bybit(110072)],
        "kucoin" => vec![(200, json!({"code": "102426", "msg": "Duplicate user-defined unique order ID"}))],
        // Отказ Phemex приходит в code или в bizError принятого запроса (trade.rs accepted).
        "phemex" => vec![
            (200, json!({"code": 11085, "msg": "TE_CL_ORD_ID_DUPLICATE", "data": null})),
            (200, json!({"code": 0, "msg": "", "data": {"bizError": 11085, "ordStatus": "Rejected"}})),
        ],
        "poloniex" => vec![(400, json!({"code": 21312, "message": "Client orderId already exists"}))],
        "okx" => vec![(200, json!({"code": "1", "msg": "", "data": [{"ordId": "", "clOrdId": "x", "sCode": "51016", "sMsg": "Client order ID already exists."}]}))],
        "bitget" => vec![(400, json!({"code": "43118", "msg": "clientOrderId duplicate", "data": null}))],
        "htx" => vec![(200, json!({"status": "error", "err-code": "invalid-client-order-id", "err-msg": "duplicate", "data": null}))],
        _ => vec![],
    }
}

/// Обмен узнаёт, что ордер с этим ID уже есть; у обычного ордера и у рыночной продажи тот же ответ — прежний отказ.
#[tokio::test]
async fn duplicate_code_means_exists() {
    let mut seen = 0;
    for v in MULTI {
        for no in duplicate(v) {
            seen += 1;
            let s = open("duplicate", v).await;
            s.e.srv.on(bench::case(v).place, Some(no.clone()));
            let (req, _) = s.x.prepare_order(swap_ask(&s)).await.unwrap();
            let e = s.x.trade(req).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::DuplicateOrderId, "{v}: {e:?}");
            let e = s.x.trade(swap_ask(&s)).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::OrderRejected, "{v}: {e:?}");
            let e = s.x.trade_market_sell(s.ask(&pair(coin(v), BASE), Side::Sell)).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::OrderRejected, "{v}, рыночная: {e:?}");
            assert_eq!(s.orders().len(), 3, "{v}");
        }
    }
    assert_eq!(seen, 10);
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

/// Сроки — таблица 6.6 проекта, в миллисекундах числами: окно, опережение часов, память ID. Биржа, где сроки не подтверждены, — без значения.
#[tokio::test]
async fn proof_table_matches_docs() {
    for v in MULTI {
        let e = bench::env("770-proof", v, None, None).await;
        let want: Option<[u64; 3]> = match v {
            // 60 с и 90 дней.
            "binance" => Some([60_000, 60_000, 7_776_000_000]),
            // 5 с и 2 часа.
            "bingx" => Some([5_000, 5_000, 7_200_000]),
            // venue.recv_window_ms стенда — 5000; метка — 1 с вперёд; 24 часа.
            "bybit" => Some([5_000, 1_000, 86_400_000]),
            // 5 минут и 2 часа.
            "htx" => Some([300_000, 300_000, 7_200_000]),
            // 60 с и 2 дня.
            "kucoin" => Some([60_000, 60_000, 172_800_000]),
            // 60 с, метка — 1 с вперёд, 7 дней.
            "mexc" => Some([60_000, 1_000, 604_800_000]),
            // 30 с и 2 часа.
            "okx" => Some([30_000, 30_000, 7_200_000]),
            // 30 с и 90 дней истории.
            "bitget" => Some([30_000, 30_000, 7_776_000_000]),
            // 1 минута и 7 дней: столько в истории живут отменённые.
            "poloniex" => Some([60_000, 60_000, 604_800_000]),
            // Сроки не подтверждены страницей — решает человек.
            "gate" | "kraken" | "phemex" | "xt" => None,
            _ => unreachable!("{v}"),
        };
        let x = bench::venue(&e, v);
        assert_eq!(x.order_proof().map(|p| [p.window_ms, p.lead_ms, p.memory_ms]), want, "{v}");
        // Повтор ID отклоняет только Bybit: у остальных новая попытка — с новым.
        assert_eq!(x.order_proof().is_some_and(|p| p.same_id), v == "bybit", "{v}");
        // Счёт ордера обмена — тот же, что расчётный; OKX расчётного по-прежнему не называет, а этот называет.
        let (settlement, swap) = (x.settlement_account().ok(), x.swap_account().ok());
        if v == "okx" {
            assert!(settlement.is_none() && swap.is_some());
        } else {
            assert_eq!(settlement, swap, "{v}");
        }
    }
}

/// Площадка без обмена (CoinEx): готовить нечего, доказать нельзя — ответы контракта по умолчанию.
#[tokio::test]
async fn venue_without_swap_refuses() {
    let e = bench::env("770-none", "coinex", None, None).await;
    let x = bench::venue(&e, "coinex");
    let no = x.prepare_order(bench::ask("coinex", Side::Buy)).await.unwrap_err();
    assert_eq!((no.code, x.order_proof()), (ErrorCode::NotApplicable, None));
    let saved = arb::gateway::pending::PendingRef::withdraw("b770");
    assert_eq!(x.find_order(&saved, chrono::Utc::now()).await.unwrap_err().code, ErrorCode::NotApplicable);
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

/// «w», 9 цифр метки попытки и только потом номер сделки: обрезка по длине метку не съест.
fn attempt_first(id: &str) -> bool {
    let (mark, deal) = id.split_at(10);
    mark.starts_with('w') && mark[1..].bytes().all(|b| b.is_ascii_digit()) && deal.trim_start_matches('_').starts_with("2026123012")
}

/// Метки выданы вперёд часов больше чем на минуту: пока часы их не догонят, время для вывода стоит. Возвращает последнюю.
fn ahead() -> i64 {
    let far = chrono::Utc::now().timestamp_millis() + 90_000;
    loop {
        let last = arb::gateway::attempt_ms::next();
        if last > far {
            return last;
        }
    }
}

/// На сколько метка ID (9 цифр после буквы) дальше `from`.
fn since(id: &str, from: i64) -> i64 {
    let mark: i64 = id[1..10].parse().unwrap_or_else(|_| panic!("{id}: метки нет"));
    (mark - from).rem_euclid(1_000_000_000)
}

/// Два вывода подряд, когда время стоит, — две части одной сделки в одну миллисекунду: ID разные и после обрезки. После обрезки номера части в ID
/// нет (у KuCoin — при любой монете): без своей метки ID совпали бы.
#[tokio::test]
async fn withdraw_mark_is_never_repeated() {
    for v in ["binance", "bingx", "bitget", "bybit", "gate", "kucoin", "mexc", "okx", "xt"] {
        let last = ahead();
        let one = withdraw_id(v, "20261230123456789LONGCOINv2u").await;
        let two = withdraw_id(v, "20261230123456789LONGCOINv3u").await;
        assert_ne!(one, two, "{v}");
        assert!((1..1000).contains(&since(&one, last)) && since(&two, last) > since(&one, last), "{v}: {one}, {two}, последняя метка {last}");
        assert!(v != "kucoin" || one[10..] == two[10..], "{v}: {one}, {two}");
    }
    let last = ahead();
    type Make = fn(&str) -> String;
    let made: [(&str, Make); 2] = [
        ("htx", |d| arb::venues::htx::order_rules::client_oid('w', d, arb::venues::htx::transfers::MAX_WITHDRAW_CID)),
        ("coinex", |d| arb::venues::coinex::order_rules::client_id('w', d)),
    ];
    for (v, make) in made {
        let (one, two) = (make("20261230123456789LONGCOINv2u"), make("20261230123456789LONGCOINv3u"));
        assert!(since(&two, last) > since(&one, last) && since(&two, last) < 1000, "{v}: {one}, {two}");
    }
}

/// ID обычного ордера — время, а не метка вывода: метки ушли вперёд часов, а в запросе ордера их нет ни у одной биржи.
#[tokio::test]
async fn order_id_is_not_a_withdraw_mark() {
    for v in MULTI {
        let s = open("order-mark", v).await;
        let last = ahead();
        let _ = s.x.trade(s.ask(&pair(coin(v), BASE), Side::Buy)).await;
        let sent = s.orders();
        assert!(!sent.is_empty(), "{v}: ордер не ушёл");
        for text in &sent {
            let digits = text.as_bytes();
            let near = |w: &[u8]| {
                let n = w.iter().all(u8::is_ascii_digit).then(|| String::from_utf8_lossy(w).parse::<i64>().unwrap());
                n.is_some_and(|n| (n - last).rem_euclid(1_000_000_000) < 1000 || (last - n).rem_euclid(1_000_000_000) < 1000)
            };
            assert!(!digits.windows(9).any(near), "{v}: в ордере метка вывода {last}: {text}");
        }
    }
    let last = ahead();
    let id = arb::venues::coinex::order_rules::client_id('b', "d");
    assert!(since(&id, last) > 1000, "coinex: {id}");
}

/// ID вывода, ушедший бирже `v` по сделке `deal`.
async fn withdraw_id(v: &'static str, deal: &str) -> String {
    let set = [
        ("venue.withdraw_wallet", json!("spot")),
        ("venue.withdraw_history_min_ms", json!(1)),
        ("venue.withdraw_wallet_type", json!(1)),
        ("venue.withdraw_account", json!("UTA")),
        ("venue.history_window_s", json!(3600)),
        ("venue.bsc_network", json!("BEP20")),
    ];
    let e = bench::env("770-relay", v, None, None).await;
    for (k, value) in set {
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
    all[from..].chars().take_while(|c| word(*c)).collect()
}

/// ID вывода второй части возврата длиннее на два знака (проект 6.8): у каждой биржи со своим ID вывода он не длиннее её предела, а метка попытки цела. Phemex
/// и Kraken своего ID вывода не имеют, у Poloniex в нём нет номера сделки.
#[tokio::test]
async fn relay_id_fits_every_exchange() {
    let deal = "20261230123456789LONGCOINv2up2";
    for (v, max) in [("binance", 32), ("bingx", 99), ("bitget", 32), ("bybit", 32), ("gate", 32), ("kucoin", 20), ("mexc", 32), ("okx", 32), ("xt", 32)] {
        let id = withdraw_id(v, deal).await;
        assert!(id.len() <= max && attempt_first(&id), "{v}: {id}");
    }
    let id = arb::venues::htx::order_rules::client_oid('w', deal, arb::venues::htx::transfers::MAX_WITHDRAW_CID);
    assert!(id.len() <= 32 && attempt_first(&id), "{id}");
}
