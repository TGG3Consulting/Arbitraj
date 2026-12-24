//! Файл: tests/phemex_withdraw_page_619.rs
//! Что проверяет: решение 619 (К15) — статусы нескольких выводов Phemex в интервале venue.status_poll_ms берутся из одного
//! запроса истории выводов; созданный вывод делает страницу устаревшей: следующий статус — новый запрос.
//! Настоящий транспорт адаптера и локальный сервер; вид ответов — из документации (#query-withdraw-history-records,
//! #create-withdraw-request), числа — параметры теста.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::phemex, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;

use std::collections::HashMap;

use arb::core::types::{Asset, TransferStatus, VenueId, WithdrawRequest};
use arb::venues::phemex::{symbols::Symbols, symbols_parse::Parsed, transfers};
use serde_json::{Value, json};

const LIST: &str = "GET /phemex-withdraw/wallets/api/withdrawHist?";
const ADDR: &str = "0x7f179f0808d7c43f750d154e026c07c069ae97ba";

fn row(id: u64) -> Value {
    json!({ "id": id, "currency": "USDT", "chainName": "BEP20", "address": ADDR, "amountEv": 500_000_000, "feeEv": 0, "submitedAt": 1,
        "txHash": "0x01", "status": "Success" })
}

#[tokio::test]
async fn several_withdrawals_share_one_history_request() {
    let s = [("phemex.api_key", "k"), ("phemex.api_secret", "s")];
    let x = [("venue.recv_window_ms", json!(5000)), ("venue.history_rows", json!(50)), ("venue.status_poll_ms", json!(600_000))];
    let e = lost::env("page", "phemex", &s, &x).await;
    let c = ctx_619!(phemex, e);
    let symbols = Symbols::default();
    let scales = HashMap::from([("USDT".to_string(), 8)]);
    symbols.load(Parsed { pairs: HashMap::new(), scales, skipped: vec![] }, chrono::Utc::now());
    e.srv.on(LIST, Some((200, json!({ "code": 0, "data": [row(1), row(2), row(3)] }))));
    let status = |id: &'static str| transfers::withdrawal_status(&c, &symbols, id);
    let (a, b, d) = tokio::join!(status("1"), status("2"), status("3"));
    for t in [a, b, d, status("1").await] {
        assert_eq!(t.unwrap().status, TransferStatus::Sent);
    }
    assert_eq!(e.srv.hits(LIST), 1, "один запрос на все выводы интервала");

    let created = json!({ "code": 0, "data": { "id": 4, "amountRv": "5", "feeRv": "0", "status": "Pending Review" } });
    e.srv.on("POST /phemex-withdraw/wallets/api/createWithdraw", Some((200, created)));
    let req = WithdrawRequest {
        venue: VenueId("phemex".into()),
        asset: Asset { chain: None, ticker: "USDT".into(), contract: None },
        network: "BEP20".into(),
        address: ADDR.into(),
        amount: "5".parse().unwrap(),
        deal_id: "d619".into(),
    };
    assert_eq!(transfers::withdraw(&c, &symbols, req).await.unwrap().venue_ref, "4");
    e.srv.on(LIST, Some((200, json!({ "code": 0, "data": [row(4), row(1)] }))));
    assert_eq!(status("4").await.unwrap().venue_ref, "4");
    status("1").await.unwrap();
    assert_eq!(e.srv.hits(LIST), 2, "вывод создан — страница прочитана заново один раз");
}
