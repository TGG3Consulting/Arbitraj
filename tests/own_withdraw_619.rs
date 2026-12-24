//! Файл: tests/own_withdraw_619.rs
//! Что проверяет: решение 619 (К2) — ответ на вывод потерян. Ошибка «итог неизвестен» несёт «чем найти» (Binance,
//! Poloniex, Phemex, CoinEx). Phemex и Kraken своего ID вывода не дают: наш — ровно одна запись той же монеты, сети, адреса
//! и суммы после отправки; две — человек; чужая или более ранняя — «пока не найден», никогда не «не ушёл»; одна запись не
//! достаётся двум выводам. CoinEx — по своей метке remark, с чужими реквизитами — человек.
//! Настоящий транспорт адаптеров и локальный сервер; вид ответов — из документации бирж, числа — параметры теста.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::{binance, poloniex, phemex, kraken, coinex}, tests/common.

#[path = "common/lost_reply_619.rs"]
mod lost;

use std::collections::HashMap;

use arb::core::types::{Asset, TransferStatus, VenueId, WithdrawRequest};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::pending::PendingRef;
use arb::venues::{binance, coinex, kraken, phemex, poloniex};
use serde_json::{Value, json};

const ADDR: &str = "0x7f179f0808d7c43f750d154e026c07c069ae97ba";
const PHEMEX_LIST: &str = "GET /phemex-withdraw/wallets/api/withdrawHist?";

fn request(venue: &str, amount: &str) -> WithdrawRequest {
    WithdrawRequest {
        venue: VenueId(venue.into()),
        asset: Asset { chain: None, ticker: "USDT".into(), contract: None },
        network: "BEP20".into(),
        address: ADDR.into(),
        amount: amount.parse().unwrap(),
        deal_id: "d619".into(),
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// «Чем найти» ошибки «итог неизвестен».
fn pending(venue: &str, e: GatewayError) -> PendingRef {
    assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{venue}: {}", e.message);
    *e.pending.unwrap_or_else(|| panic!("{venue}: нет «чем найти»"))
}

#[tokio::test]
async fn lost_reply_of_venues_with_own_id_keeps_that_id() {
    let s = [("binance.api_key", "k"), ("binance.api_secret", "s")];
    let x = [
        ("venue.recv_window_ms", json!(5000)),
        ("venue.withdraw_wallet", json!("spot")),
        ("venue.withdraw_history_min_ms", json!(1)),
    ];
    let e = lost::env("own", "binance", &s, &x).await;
    e.srv.on("GET /sapi/v1/capital/withdraw/history", Some((200, json!([]))));
    e.srv.on("POST /sapi/v1/capital/withdraw/apply", None);
    let c = ctx_619!(binance, e, taps);
    let p = pending("binance", binance::transfers::withdraw(&c, request("binance", "5")).await.unwrap_err());
    assert!(e.srv.last("POST /sapi/v1/capital/withdraw/apply").contains(&format!("withdrawOrderId={}", p.key())));

    let s = [("poloniex.api_key", "k"), ("poloniex.api_secret", "s")];
    let e = lost::env("own", "poloniex", &s, &[("venue.history_window_s", json!(3600))]).await;
    e.srv.on("GET /wallets/activity", Some((200, json!({ "withdrawals": [] }))));
    e.srv.on("POST /v2/wallets/withdraw", None);
    let c = ctx_619!(poloniex, e);
    let p = pending("poloniex", poloniex::transfers::withdraw(&c, request("poloniex", "5")).await.unwrap_err());
    assert!(e.srv.last("POST /v2/wallets/withdraw").contains(&format!("\"withdrawOrderId\":\"{}\"", p.key())));
}

/// Запись истории выводов Phemex (#query-withdraw-history-records): сумма 5 USDT, масштаб 8.
fn phemex_row(id: u64, ms: i64) -> Value {
    json!({ "id": id, "currency": "USDT", "chainName": "BEP20", "address": ADDR, "amountEv": 400_000_000, "feeEv": 100_000_000,
        "submitedAt": ms, "status": "Pending Review" })
}

#[tokio::test]
async fn phemex_withdrawal_is_ours_only_when_it_is_the_single_match() {
    let s = [("phemex.api_key", "k"), ("phemex.api_secret", "s")];
    let e = lost::env("own", "phemex", &s, &[("venue.recv_window_ms", json!(5000)), ("venue.history_rows", json!(50))]).await;
    let list = |rows: Vec<Value>| e.srv.on(PHEMEX_LIST, Some((200, json!({ "code": 0, "data": rows }))));
    list(vec![]);
    e.srv.on("POST /phemex-withdraw/wallets/api/createWithdraw", None);
    let (c, symbols) = (ctx_619!(phemex, e), phemex::symbols::Symbols::default());
    let scales = HashMap::from([("USDT".to_string(), 8)]);
    symbols.load(phemex::symbols_parse::Parsed { pairs: HashMap::new(), scales, skipped: vec![] }, chrono::Utc::now());
    let req = || request("phemex", "5");
    let a = pending("phemex", phemex::transfers::withdraw(&c, &symbols, req()).await.unwrap_err());
    let ask = |p: PendingRef| {
        let (c, symbols) = (&c, &symbols);
        async move { phemex::resolve::withdraw(c, symbols, req(), &p).await }
    };
    // Раньше отправки, другой адрес, другая сумма — не наши; «не найден», а не «не ушёл».
    let (mut other, mut sum) = (phemex_row(92, now_ms()), phemex_row(93, now_ms()));
    other["address"] = json!("0x0000000000000000000000000000000000000001");
    sum["amountEv"] = json!(400_000_001);
    list(vec![phemex_row(91, now_ms() - 60_000), other, sum]);
    assert!(ask(a.clone()).await.unwrap().is_none());
    // Две подходящие — человек.
    list(vec![phemex_row(95, now_ms()), phemex_row(94, now_ms())]);
    assert_eq!(ask(a.clone()).await.unwrap_err().code, ErrorCode::NotApplicable);
    // Ровно одна — наша; повторный вопрос даёт её же, а второму такому же выводу она не достаётся.
    list(vec![phemex_row(94, now_ms())]);
    for _ in 0..2 {
        let t = ask(a.clone()).await.unwrap().unwrap();
        assert_eq!((t.venue_ref.as_str(), t.status), ("94", TransferStatus::Pending));
    }
    let b = PendingRef { client_id: Some("w2_d619".into()), ..a.clone() };
    assert!(ask(b.clone()).await.unwrap().is_none());
    list(vec![phemex_row(96, now_ms()), phemex_row(94, now_ms())]);
    assert_eq!(ask(b).await.unwrap().unwrap().venue_ref, "96");
    // Времени отправки нет (сверка книги фонда после перезапуска) — человек.
    assert_eq!(ask(PendingRef::withdraw("w3")).await.unwrap_err().code, ErrorCode::NotApplicable);
}

#[tokio::test]
async fn kraken_withdrawal_is_ours_only_when_it_is_the_single_match() {
    let s = [("kraken.api_key", "k"), ("kraken.api_secret", "c2VjcmV0")];
    let e = lost::env("own", "kraken", &s, &[("venue.funding_list_limit", json!(50))]).await;
    let c = ctx_619!(kraken, e, lane);
    let usdt = |a: &str| json!({ "asset": { "class": "currency", "name": "USDT" }, "amount": a });
    let row = |id: &str, amount: &str, ms: i64| {
        let at = chrono::DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339();
        json!({ "withdrawal_id": id, "method_id": "m1", "address_id": "a1", "amount": usdt(amount), "fee": usdt("1"), "create_time": at,
            "status": "pending" })
    };
    let list = |rows: Vec<Value>| e.srv.on("GET /funding/v1/withdrawals", Some((200, json!({ "withdrawals": rows }))));
    let x = kraken::withdraw_search::Sent { method_id: "m1".into(), address_id: "a1".into(), coin: "USDT".into(), amount: "5".parse().unwrap() };
    let sent_at_s = Some(now_ms() / 1000);
    let p = PendingRef { sent_at_s, parse: serde_json::to_value(&x).ok(), ..PendingRef::withdraw("w1_d619") };
    let ask = |p: PendingRef| {
        let c = &c;
        async move { kraken::resolve::withdraw(c, request("kraken", "5"), &p).await }
    };
    let mut foreign = row("K2", "5", now_ms());
    foreign["address_id"] = json!("a2");
    list(vec![row("K1", "5", now_ms() - 60_000), foreign, row("K3", "6", now_ms())]);
    assert!(ask(p.clone()).await.unwrap().is_none());
    list(vec![row("K5", "5", now_ms()), row("K4", "4", now_ms())]);
    assert_eq!(ask(p.clone()).await.unwrap_err().code, ErrorCode::NotApplicable);
    list(vec![row("K4", "4", now_ms())]);
    assert_eq!(ask(p.clone()).await.unwrap().unwrap().venue_ref, "K4");
    let second = PendingRef { client_id: Some("w2_d619".into()), ..p.clone() };
    assert!(ask(second).await.unwrap().is_none());
    assert_eq!(ask(PendingRef { parse: None, ..p }).await.unwrap_err().code, ErrorCode::NotApplicable);
}

#[tokio::test]
async fn coinex_withdrawal_is_found_by_its_remark_and_checked() {
    let s = [("coinex.api_key", "k"), ("coinex.api_secret", "s")];
    let x = [("venue.recv_window_ms", json!(5000)), ("venue.history_page_limit", json!(50))];
    let e = lost::env("own", "coinex", &s, &x).await;
    let list = |rows: Vec<Value>| e.srv.on("GET /v2/assets/withdraw", Some((200, json!({ "code": 0, "message": "OK", "data": rows }))));
    list(vec![]);
    e.srv.on("POST /v2/assets/withdraw", None);
    let c = ctx_619!(coinex, e);
    let p = pending("coinex", coinex::transfers::withdraw(&c, request("coinex", "5")).await.unwrap_err());
    let ask = || coinex::resolve::withdraw(&c, request("coinex", "5"), &p);
    assert!(ask().await.unwrap().is_none());
    let row = json!({ "withdraw_id": 206, "created_at": now_ms(), "ccy": "USDT", "chain": "BEP20", "to_address": ADDR, "amount": "5",
        "tx_fee": "1", "status": "created", "remark": p.key() });
    list(vec![row.clone()]);
    assert_eq!(ask().await.unwrap().unwrap().venue_ref, "206");
    let changes = [
        ("ccy", json!("USDC")),
        ("chain", json!("TRC20")),
        ("to_address", json!("0x01")),
        ("amount", json!("7")),
        ("created_at", json!(now_ms() - 600_000)),
    ];
    for (field, v) in changes {
        let mut r = row.clone();
        r[field] = v;
        list(vec![r]);
        assert_eq!(ask().await.unwrap_err().code, ErrorCode::NotApplicable, "{field}");
    }
}
