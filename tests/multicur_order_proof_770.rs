//! Файл: tests/multicur_order_proof_770.rs
//! Что проверяет: решение 770, П6.2 (проект 6.6, условие 2) — вопрос «есть ли ордер с этим своим ID» (Venue::find_order): «нет» — только прочитанный ответ биржи с
//! её кодом (у Bybit — оба пустых списка, у Bitget и Poloniex — ещё и история ордеров); сбой, лимит, пустой и чужой ответ — ошибка. Только чтение: ни
//! отмены, ни ордера. Настоящие адаптеры ходят в локальный сервер, ответы составлены по документации (ссылки — errors.rs и order_state.rs биржи).
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::core::types::Side;
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::gateway::order_proof::{OrderFound, OwnOrder};
use arb::gateway::pending::PendingRef;
use band_688_common as bench;
use chrono::{DateTime, Duration, Utc};
use multicur_pairs_common::{BASE, MULTI, Shop, coin, pair, replies, shop, symbol};
use serde_json::{Value, json};

/// Биржи, у которых ответ «ордера нет» назван документами.
const NAMED: [&str; 6] = ["binance", "bybit", "htx", "okx", "bitget", "poloniex"];
/// Свой ID ордера, о котором спрашивают.
const ID: &str = "b123456789d770";

type Reply = Option<(u16, Value)>;

/// Запросы по порядку: по своему ID, затем второе чтение, если оно есть.
fn reads(v: &str) -> Vec<&'static str> {
    match v {
        "binance" => vec!["GET /api/v3/order?"],
        "bybit" => vec!["GET /v5/order/realtime?", "GET /v5/order/history?"],
        "htx" => vec!["GET /v1/order/orders/getClientOrder?"],
        "okx" => vec!["GET /api/v5/trade/order?"],
        "bitget" => vec!["GET /api/v2/spot/trade/orderInfo?", "GET /api/v2/spot/trade/history-orders?"],
        _ => vec!["GET /orders/cid:", "GET /orders/history?"],
    }
}

fn list(v: &str, rows: Vec<Value>) -> Reply {
    Some((200, match v {
        "bybit" => json!({"retCode": 0, "retMsg": "OK", "result": {"list": rows}, "time": 1}),
        "bitget" => json!({"code": "00000", "msg": "success", "data": rows}),
        _ => json!(rows),
    }))
}

/// Ответы «ордера нет» на каждый из запросов.
fn absent(v: &str) -> Vec<Reply> {
    match v {
        "binance" => vec![Some((400, json!({"code": -2013, "msg": "Order does not exist."})))],
        "htx" => vec![Some((200, json!({"status": "error", "err-code": "base-record-invalid", "err-msg": "record invalid", "data": null})))],
        "okx" => vec![Some((200, json!({"code": "51603", "msg": "Order does not exist", "data": []})))],
        "poloniex" => vec![Some((400, json!({"code": 21301, "message": "Order not found"}))), list(v, vec![])],
        _ => vec![list(v, vec![]), list(v, vec![])],
    }
}

/// Отказ биржи не об этом: другой код.
fn other_code(v: &str) -> Reply {
    Some(match v {
        "binance" => (400, json!({"code": -2011, "msg": "Unknown order sent."})),
        "bybit" => (200, json!({"retCode": 10001, "retMsg": "params error", "result": {}, "time": 1})),
        "htx" => (200, json!({"status": "error", "err-code": "base-symbol-error", "err-msg": "The symbol is invalid", "data": null})),
        "okx" => (200, json!({"code": "51001", "msg": "Instrument ID does not exist", "data": []})),
        "bitget" => (400, json!({"code": "40034", "msg": "Parameter does not exist", "data": null})),
        _ => (400, json!({"code": 24101, "message": "Invalid symbol"})),
    })
}

/// Ответы, похожие на «ордера нет», но не названные таким ответом на этот вопрос: соседний код с тем же текстом. У HTX — not-found и base-not-found, у Bybit — коды
/// «Order does not exist» прочих запросов (документы бирж, шапки errors.rs); коды OKX, Bitget и Poloniex выдуманы: проверяется, что решает код, а не текст и не его начало.
fn neighbours(v: &str) -> Vec<Reply> {
    let reply = |code: &str| {
        let n = code.parse::<i64>().unwrap_or_default();
        Some(match v {
            "binance" => (400, json!({"code": n, "msg": "Order does not exist."})),
            "bybit" => (200, json!({"retCode": n, "retMsg": "Order does not exist", "result": {}, "time": 1})),
            "htx" => (200, json!({"status": "error", "err-code": code, "err-msg": "record invalid", "data": null})),
            "okx" => (200, json!({"code": code, "msg": "Order does not exist", "data": []})),
            "bitget" => (400, json!({"code": code, "msg": "Order does not exist", "data": null})),
            _ => (400, json!({"code": n, "message": "Order not found"})),
        })
    };
    let codes: &[&str] = match v {
        "binance" => &["-2011", "-20130"],
        "bybit" => &["110001", "170213"],
        "htx" => &["not-found", "base-not-found", "base-record-invalid-x"],
        "okx" => &["51600", "516030"],
        "bitget" => &["31000", "310070"],
        _ => &["21300", "213010"],
    };
    codes.iter().map(|c| reply(c)).collect()
}

/// Запись об ордере с таким своим ID, как её отдаёт этот запрос.
fn record(v: &str, client: &str) -> Reply {
    let row = match v {
        "binance" => json!({"symbol": "X", "orderId": "71", "clientOrderId": client, "status": "FILLED"}),
        "bybit" => json!({"orderId": "71", "orderLinkId": client, "orderStatus": "Filled"}),
        "htx" => json!({"id": "71", "client-order-id": client, "state": "filled"}),
        "okx" => json!({"ordId": "71", "clOrdId": client, "state": "filled"}),
        "bitget" => json!({"orderId": "71", "clientOid": client, "status": "filled"}),
        _ => json!({"id": "71", "clientOrderId": client, "state": "FILLED"}),
    };
    match v {
        "bybit" | "bitget" => list(v, vec![row]),
        "htx" => Some((200, json!({"status": "ok", "data": row}))),
        "okx" => Some((200, json!({"code": "0", "msg": "", "data": [row]}))),
        _ => Some((200, row)),
    }
}

fn found(v: &str) -> PendingRef {
    PendingRef::order(&symbol(v, coin(v), "USDT"), ID, 100.into(), &BASE)
}

/// Ставит ответы на все запросы биржи, кроме номера `but` — у него свой.
fn set(s: &Shop, but: Option<(usize, Reply)>) {
    for (n, (path, usual)) in reads(s.v).into_iter().zip(absent(s.v)).enumerate() {
        let reply = but.as_ref().filter(|(at, _)| *at == n).map_or(usual, |(_, r)| r.clone());
        s.e.srv.on(path, reply);
    }
}

async fn ask(s: &Shop, sent: DateTime<Utc>) -> GatewayResult<OrderFound> {
    s.x.find_order(&found(s.v), sent).await
}

/// Ни отмены, ни ордера: одно чтение на каждый запрос биржи.
fn only_reads(s: &Shop, n: usize, want: usize) {
    let new: Vec<String> = s.e.srv.frames().into_iter().skip(n).map(|(h, _)| h.lines().next().unwrap().to_string()).collect();
    let known = reads(s.v);
    assert_eq!(new.len(), want, "{}: {new:?}", s.v);
    assert!(new.iter().zip(&known).all(|(got, path)| got.starts_with(path)), "{}: {new:?}", s.v);
}

/// Лимит запросов ставит паузу биржи на весь процесс — он в tests/multicur_order_limit_770.rs.
#[tokio::test]
async fn absent_only_when_exchange_says_so() {
    for v in NAMED {
        let s = shop("proof", v).await;
        let now = Utc::now();
        let all = reads(v).len();

        set(&s, None);
        let n = s.e.srv.frames().len();
        assert_eq!(ask(&s, now).await.unwrap(), OrderFound::Absent, "{v}");
        only_reads(&s, n, all);
        // Второй ID биржу не путает: спрошен именно этот.
        assert!(s.e.srv.last(reads(v)[0]).contains(ID), "{v}: {}", s.e.srv.last(reads(v)[0]));

        // Ордер есть: в первом ответе и — у кого чтений два — только во втором.
        for at in 0..all {
            let row = record(v, ID);
            let row = if v == "poloniex" && at == 1 { row.map(|(c, x)| (c, json!([x]))) } else { row };
            set(&s, Some((at, row)));
            let n = s.e.srv.frames().len();
            assert_eq!(ask(&s, now).await.unwrap(), OrderFound::There("71".into()), "{v}, чтение {at}");
            only_reads(&s, n, at + 1);
        }

        // Не прочитали — любое из чтений.
        let broken: Vec<(&str, Reply)> = vec![
            ("нет ответа", None),
            ("сбой биржи", Some((500, json!({})))),
            ("пустое тело", Some((200, json!({})))),
            ("пустые данные", Some((200, json!({"code": "0", "retCode": 0, "status": "ok", "data": null, "result": {}})))),
            ("другой код", other_code(v)),
        ];
        for (what, reply) in broken {
            for at in 0..all {
                set(&s, Some((at, reply.clone())));
                let got = ask(&s, now).await;
                assert!(got.is_err(), "{v}, {what}, чтение {at}: {got:?}");
            }
        }
        // Похожий ответ с другим кодом — тоже не «нет».
        for reply in neighbours(v) {
            for at in 0..all {
                set(&s, Some((at, reply.clone())));
                let got = ask(&s, now).await;
                assert!(got.is_err(), "{v}, чтение {at}, {reply:?}: {got:?}");
            }
        }
        // «Ордера нет» в теле ответа о сбое биржи — не ответ на вопрос.
        for status in [500, 503] {
            for at in 0..all {
                set(&s, Some((at, absent(v)[at].clone().map(|(_, body)| (status, body)))));
                let got = ask(&s, now).await;
                assert!(got.is_err(), "{v}, HTTP {status}, чтение {at}: {got:?}");
            }
        }
        // На вопрос о своём ID пришла запись о другом: это не «нет» и не наш ордер. Чужие строки истории Bitget и Poloniex — обычное дело: она всей пары.
        set(&s, Some((0, record(v, "b987654321d770"))));
        assert_eq!(ask(&s, now).await.unwrap_err().code, ErrorCode::BadResponse, "{v}");
        // Записи без символа или своего ID — спрашивать нечем, запросов нет.
        let n = s.e.srv.frames().len();
        let nothing = PendingRef { client_id: None, ..found(v) };
        assert!(s.x.find_order(&nothing, now).await.is_err(), "{v}");
        assert_eq!(s.e.srv.frames().len(), n, "{v}");

        if ["bitget", "poloniex"].contains(&v) {
            history(&s, now).await;
        }
    }
}

/// История — своей пары и с момента отправки; полная страница или срок длиннее одного запроса — «нет» не доказано.
async fn history(s: &Shop, now: DateTime<Utc>) {
    let v = s.v;
    let path = reads(v)[1];
    let full = if v == "bitget" { 100 } else { 1000 };
    let rows = |n: usize| -> Vec<Value> {
        let row = |i: usize| if v == "bitget" { json!({"orderId": i.to_string(), "clientOid": format!("x{i}")}) } else { json!({"id": i.to_string(), "clientOrderId": format!("x{i}")}) };
        (0..n).map(row).collect()
    };
    let sent = now - Duration::hours(5);
    if v == "bitget" {
        // Коды «ордера нет» ничего не доказывают без истории: она прочитана — «нет», не прочитана — ответа нет, нашла — ордер есть.
        for code in ["31007", "40109", "43001", "45057"] {
            let no = Some((400, json!({"code": code, "msg": "Order does not exist", "data": null})));
            for (second, want) in [(list(v, vec![]), Some(OrderFound::Absent)), (Some((500, json!({}))), None), (record(v, ID), Some(OrderFound::There("71".into())))] {
                set(s, Some((0, no.clone())));
                s.e.srv.on(path, second);
                let n = s.e.srv.frames().len();
                assert_eq!(ask(s, sent).await.ok(), want, "{code}");
                only_reads(s, n, 2);
            }
        }
    }
    set(s, Some((1, list(v, rows(full - 1)))));
    assert_eq!(ask(s, sent).await.unwrap(), OrderFound::Absent, "{v}: строки других ордеров");
    let q = s.e.srv.last(path);
    assert!(s.has(&q, coin(v), "USDT"), "{v}: {q}");
    let of = |k: &str| q.split(&format!("{k}=")).nth(1).unwrap_or_else(|| panic!("{v}: нет {k} в {q}")).split(['&', ' ']).next().unwrap().to_string();
    assert_eq!(of("startTime"), (sent.timestamp_millis() - 300_000).to_string(), "{v}");
    assert!(of("endTime").parse::<i64>().unwrap() >= now.timestamp_millis(), "{v}: {q}");
    assert_eq!(of("limit"), full.to_string(), "{v}");
    if v == "poloniex" {
        assert_eq!(of("hideCancel"), "false");
    }
    set(s, Some((1, list(v, rows(full)))));
    assert!(ask(s, sent).await.is_err(), "{v}: страница полна");
    set(s, None);
    let old = ask(s, now - Duration::days(31)).await;
    if v == "poloniex" {
        assert!(old.is_err(), "{old:?}");
    } else {
        assert_eq!(old.unwrap(), OrderFound::Absent);
    }
}

/// Ответ «ордера нет» документами не назван — решает человек, биржу не спрашиваем.
#[tokio::test]
async fn unnamed_answer_is_not_asked() {
    let rest: Vec<&str> = MULTI.into_iter().filter(|v| !NAMED.contains(v)).collect();
    assert_eq!(rest, ["mexc", "kucoin", "bingx", "gate", "kraken", "phemex", "xt"]);
    for v in rest {
        let e = bench::env("770-unnamed", v, None, None).await;
        let x = bench::venue(&e, v);
        let no = x.find_order(&found(v), Utc::now()).await.unwrap_err();
        assert_eq!(no.code, ErrorCode::NotApplicable, "{v}");
        assert!(e.srv.frames().is_empty(), "{v}");
    }
}

/// Перезапуск после потерянного ответа: по записи prepare_order новый адаптер видит, что ордер есть.
#[tokio::test]
async fn saved_record_finds_the_order() {
    for v in NAMED {
        let s = shop("proof-saved", v).await;
        let (_, saved) = s.x.prepare_order(s.ask(&pair(coin(v), BASE), Side::Sell)).await.unwrap();
        replies::known(&s.e, v, "USDT", saved.client_id.as_deref().unwrap());
        let next = bench::venue(&s.e, v);
        assert_eq!(next.find_order(&saved, Utc::now()).await.unwrap(), OrderFound::There(replies::fact("USDT").id.into()), "{v}");
        assert!(s.orders().is_empty(), "{v}");
    }
}

/// Биржи, чей resolve_trade прячет сбой чтения за «не найден»: у них есть отдельный вопрос (Venue::own_order).
const PLAIN: [&str; 4] = ["gate", "kucoin", "mexc", "xt"];

/// Чтения отдельного вопроса по порядку.
fn plain_reads(v: &str) -> Vec<&'static str> {
    match v {
        "gate" => vec!["GET /spot/orders/t-", "GET /spot/orders?"],
        "kucoin" => vec!["GET /api/v1/hf/orders/client-order/"],
        "mexc" => vec!["GET /api/v3/order?"],
        _ => vec!["GET /v4/order?"],
    }
}

/// Её ответ «ордера нет» кодом `code`.
fn plain_no(v: &str, code: &str) -> Reply {
    Some(match v {
        "gate" => (404, json!({"label": code, "message": "Order not found"})),
        "kucoin" => (200, json!({"code": code, "msg": "order does not exist"})),
        "mexc" => (400, json!({"code": code.parse::<i64>().unwrap(), "msg": "Unknown order sent."})),
        _ => (200, json!({"rc": 1, "mc": code, "ma": [], "result": null})),
    })
}

fn plain_row(v: &str, client: &str) -> Reply {
    Some((200, match v {
        "gate" => json!({"id": "71", "text": client, "status": "closed"}),
        "kucoin" => json!({"code": "200000", "data": {"id": "71", "clientOid": client, "active": false}}),
        "mexc" => json!({"symbol": "X", "orderId": "71", "clientOrderId": client, "status": "FILLED"}),
        _ => json!({"rc": 0, "mc": "SUCCESS", "ma": [], "result": {"orderId": "71", "clientOrderId": client, "state": "FILLED"}}),
    }))
}

/// Отдельный вопрос у Gate, KuCoin, MEXC, XT: одно чтение (у Gate — ещё история законченных), без отмены и ожидания. «Нет» — только названный код; у KuCoin он не назван — её слова. Сбой, который прежний поиск
/// прятал, — ошибка.
#[tokio::test]
async fn plain_question_tells_a_failure_from_no() {
    for v in PLAIN {
        let s = shop("own", v).await;
        let id = if v == "gate" { "t-b123456789d770" } else { ID };
        let p = PendingRef { client_id: Some(id.into()), sent_at_s: Some(Utc::now().timestamp() - 60), ..found(v) };
        let reads = plain_reads(v);
        let no = plain_no(v, match v { "gate" => "ORDER_NOT_FOUND", "kucoin" => "400100", "mexc" => "-2011", _ => "ORDER_005" });
        let set = |first: Reply, second: Reply| {
            s.e.srv.on(reads[0], first);
            if let Some(path) = reads.get(1) {
                s.e.srv.on(path, second);
            }
        };
        let empty = || Some((200, json!([])));
        let n = s.e.srv.frames().len();
        set(no.clone(), empty());
        match s.x.own_order(&p).await.unwrap() {
            OwnOrder::Unnamed(words) if v == "kucoin" => assert!(words.contains("KuCoin, код 400100: order does not exist"), "{words}"),
            OwnOrder::Absent if v != "kucoin" => {}
            x => panic!("{v}: {x:?}"),
        }
        let new: Vec<String> = s.e.srv.frames().into_iter().skip(n).map(|(h, _)| h.lines().next().unwrap().to_string()).collect();
        assert!(new.len() == reads.len() && new.iter().zip(&reads).all(|(got, path)| got.starts_with(path)), "{v}: {new:?}");
        assert!(new[0].contains(id), "{v}: {new:?}");

        set(plain_row(v, id), empty());
        assert_eq!(s.x.own_order(&p).await.unwrap(), OwnOrder::There("71".into()), "{v}");
        // Сбой, пустое тело, чужая запись и «нет» в теле ответа о сбое биржи — не «нет».
        let server = no.clone().map(|(_, body)| (503, body));
        for reply in [None, Some((500, json!({}))), Some((200, json!({}))), plain_row(v, "b987654321d770"), server] {
            set(reply.clone(), empty());
            let got = s.x.own_order(&p).await;
            assert!(got.is_err(), "{v}, {reply:?}: {got:?}");
        }
        // Другой код биржи — не «нет», но и не сбой: второй раз она ответит так же. Её слова — человеку.
        let code = match v { "gate" => "INVALID_CURRENCY_PAIR", "kucoin" => "987654", "mexc" => "22222", _ => "ORDER_004" };
        set(plain_no(v, code), empty());
        assert!(matches!(s.x.own_order(&p).await.unwrap(), OwnOrder::Unnamed(w) if w.contains(code)), "{v}");
        // Ключ, права, время запроса, занятая биржа — спросить позже. Лимит ставит паузу биржи на весь процесс — он в tests/multicur_order_limit_770.rs.
        let later: &[&str] = match v {
            "gate" => &["INVALID_KEY", "FORBIDDEN", "REQUEST_EXPIRED", "TOO_BUSY"],
            "kucoin" => &["400003", "400007", "400002", "230005"],
            "mexc" => &["700002", "700007", "700003", "10073", "503"],
            _ => &["AUTH_101", "AUTH_106", "AUTH_105", "COMMON_002"],
        };
        for code in later {
            set(plain_no(v, code), empty());
            let got = s.x.own_order(&p).await;
            assert!(got.is_err(), "{v}, {code}: {got:?}");
        }
        // Прежний поиск на том же сбое говорит «не найден» — для обычных сделок так и осталось.
        set(Some((500, json!({}))), Some((500, json!({}))));
        assert!(matches!(s.x.resolve_trade(s.ask(&pair(coin(v), BASE), Side::Sell), &p).await, Ok(None)), "{v}");
        if v == "gate" {
            let path = reads[1];
            for reply in [None, Some((500, json!({}))), Some((200, json!({})))] {
                set(no.clone(), reply.clone());
                let got = s.x.own_order(&p).await;
                assert!(got.is_err(), "история, {reply:?}: {got:?}");
            }
            set(no.clone(), plain_no(v, "INVALID_PARAM_VALUE"));
            assert!(matches!(s.x.own_order(&p).await.unwrap(), OwnOrder::Unnamed(w) if w.contains("INVALID_PARAM_VALUE")));
            let row = |text: &str| json!({"id": "71", "text": text, "status": "closed"});
            set(no.clone(), Some((200, json!([row("t-x"), row(id)]))));
            assert_eq!(s.x.own_order(&p).await.unwrap(), OwnOrder::There("71".into()));
            let q = s.e.srv.last(path);
            assert!(q.contains(&format!("from={}", p.sent_at_s.unwrap())) && q.contains("status=finished"), "{q}");
            let limit: usize = q.split("limit=").nth(1).unwrap().split(['&', ' ']).next().unwrap().parse().unwrap();
            set(no.clone(), Some((200, json!(vec![row("t-x"); limit - 1]))));
            assert_eq!(s.x.own_order(&p).await.unwrap(), OwnOrder::Absent);
            set(no.clone(), Some((200, json!(vec![row("t-x"); limit]))));
            assert!(matches!(s.x.own_order(&p).await.unwrap(), OwnOrder::Unnamed(w) if w.contains("остальные Gate не показала")));
        }
        // Нечем искать — ошибка без запроса.
        let n = s.e.srv.frames().len();
        assert!(s.x.own_order(&PendingRef { client_id: None, ..p.clone() }).await.is_err(), "{v}");
        assert_eq!(s.e.srv.frames().len(), n, "{v}");
    }
    for v in MULTI.into_iter().filter(|v| !PLAIN.contains(v)) {
        let e = bench::env("770-own-none", v, None, None).await;
        let no = bench::venue(&e, v).own_order(&found(v)).await.unwrap_err();
        assert_eq!((no.code, e.srv.frames().len()), (ErrorCode::NotApplicable, 0), "{v}");
    }
}
