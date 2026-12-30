//! Файл: tests/own_withdraw_owner_619.rs
//! Что проверяет: решение 619 — чей вывод, если своего ID у биржи нет (Phemex, Kraken):
//! - прежний такой же вывод бота за секунду до отправки (в допуске часов) или в ту же миллисекунду — не наш, отставшие часы биржи — не помеха;
//! - вывод А не создан, такой же Б ушёл позже: запись Б выводу А не достаётся ни до, ни после ответа на Б;
//! - биржа назвала ID, засчитанный другому: текст для журнала, прежний владелец — к человеку;
//! - после перезапуска ID выводов из базы (сделка, возврат, перевод) заняты, вывод без исхода — в учёте.
//!
//! Настоящий транспорт адаптеров и локальный сервер; вид ответов — из документации бирж, числа — параметры теста.
//! Кто вызывает: cargo test. От чего зависит: arb::gateway::own_op, arb::venues::{phemex, kraken}, arb::core, tests/common.

#[path = "common/lost_reply_619.rs"]
mod lost;

use std::collections::HashMap;

use arb::core::cash_transfer::clue::{Clue, owned};
use arb::core::deal::Deal;
use arb::core::types::{Asset, Direction, Transfer, TransferStatus, VenueId, WithdrawRequest};
use arb::gateway::errors::ErrorCode;
use arb::gateway::own_op::{WITHDRAW_SLACK_MS, begin, claim, label, one, terms};
use arb::gateway::pending::{PendingRef, created};
use arb::venues::kraken::withdraw_search::{Sent, same_rows};
use arb::venues::phemex::{ctx::Ctx, resolve, symbols::Symbols, symbols_parse::Parsed, transfers};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const ADDR: &str = "0x7f179f0808d7c43f750d154e026c07c069ae97ba";
const LIST: &str = "GET /phemex-withdraw/wallets/api/withdrawHist?";
const SEND: &str = "POST /phemex-withdraw/wallets/api/createWithdraw";

fn request(venue: &str, amount: i64) -> WithdrawRequest {
    WithdrawRequest {
        venue: VenueId(venue.into()),
        asset: Asset { chain: None, ticker: "USDT".into(), contract: None },
        network: "BEP20".into(),
        address: ADDR.into(),
        amount: Decimal::from(amount),
        deal_id: "d619".into(),
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Запись истории выводов Phemex, масштаб 8.
fn row(id: u64, amount: i64, ms: i64) -> Value {
    json!({ "id": id, "currency": "USDT", "chainName": "BEP20", "address": ADDR, "amountEv": amount * 100_000_000, "feeEv": 0,
        "submitedAt": ms, "status": "Pending Review" })
}

struct Phemex {
    e: lost::Env,
    c: Ctx,
    s: Symbols,
}

impl Phemex {
    async fn new(test: &str) -> Self {
        let x = [("venue.recv_window_ms", json!(5000)), ("venue.history_rows", json!(50))];
        let e = lost::env(test, "phemex", &[("phemex.api_key", "k"), ("phemex.api_secret", "s")], &x).await;
        let (c, s) = (ctx_619!(phemex, e), Symbols::default());
        s.load(Parsed { pairs: HashMap::new(), scales: HashMap::from([("USDT".to_string(), 8)]), skipped: vec![] }, chrono::Utc::now());
        Self { e, c, s }
    }

    fn list(&self, rows: Vec<Value>) {
        self.e.srv.on(LIST, Some((200, json!({ "code": 0, "data": rows }))));
    }

    /// Вывод принят, биржа назвала ID.
    async fn accepted(&self, id: u64, amount: i64) {
        let d = json!({ "id": id, "amountRv": "1", "feeRv": "0", "status": "Pending Review" });
        self.e.srv.on(SEND, Some((200, json!({ "code": 0, "data": d }))));
        let t = transfers::withdraw(&self.c, &self.s, request("phemex", amount)).await.unwrap();
        assert_eq!(t.venue_ref, id.to_string());
    }

    /// Ответ на вывод потерян. Возвращает: «чем найти».
    async fn lost(&self, amount: i64) -> PendingRef {
        self.e.srv.on(SEND, None);
        let e = transfers::withdraw(&self.c, &self.s, request("phemex", amount)).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{}", e.message);
        *e.pending.unwrap()
    }

    async fn found(&self, amount: i64, p: &PendingRef) -> Option<String> {
        resolve::withdraw(&self.c, &self.s, request("phemex", amount), p).await.unwrap().map(|t| t.venue_ref)
    }
}

#[tokio::test]
async fn previous_same_withdrawal_is_not_ours_and_a_slow_exchange_clock_is_fine() {
    let x = Phemex::new("previous").await;
    x.accepted(10, 5).await;
    let before = row(10, 5, now_ms() - 1000);
    x.list(vec![before.clone()]);
    let p = x.lost(5).await;
    assert_eq!(x.found(5, &p).await, None, "прежний вывод бота");
    x.list(vec![row(11, 5, now_ms() - 1500), before]);
    assert_eq!(x.found(5, &p).await.as_deref(), Some("11"), "часы биржи отстают");

    let sent = Sent { method_id: "m".into(), address_id: "a".into(), coin: "USDT".into(), amount: Decimal::from(5) };
    let sum = json!({ "asset": { "name": "USDT" }, "amount": "5" });
    let ids = |ms: i64| {
        let at = chrono::DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339();
        let r = json!({ "withdrawal_id": "K", "method_id": "m", "address_id": "a", "amount": sum, "create_time": at });
        same_rows(&[r], &sent, 1_800_000_000).len()
    };
    let edge = 1_800_000_000_000 - WITHDRAW_SLACK_MS;
    assert_eq!((ids(edge), ids(edge - 1)), (1, 0), "Kraken: допуск часов");
}

#[tokio::test]
async fn later_same_withdrawal_never_goes_to_the_earlier_one() {
    let x = Phemex::new("later").await;
    x.list(vec![]);
    let a = x.lost(6).await;
    let b = x.lost(6).await;
    x.list(vec![row(20, 6, now_ms())]);
    assert_eq!((x.found(6, &a).await, x.found(6, &b).await), (None, None), "чья запись — не известно");
    // Биржа назвала ID третьего такого же вывода: запись занята им.
    x.accepted(20, 6).await;
    assert_eq!(x.found(6, &a).await, None);
}

/// Два одинаковых вывода одной сделки в одну миллисекунду: ключи разные, запись первого второму не достаётся.
#[test]
fn withdrawals_of_one_millisecond_are_not_one() {
    let (v, ms) = (VenueId("ms".into()), now_ms());
    let t = terms(&request("ms", 5), Decimal::from(5));
    let (a, b) = (label(ms, "d619"), label(ms, "d619"));
    assert_ne!(a, b);
    begin(&v, &a, &t);
    assert_eq!(claim(&v, "50", &a), None);
    begin(&v, &b, &t);
    assert_eq!(one(&v, &b, &t, vec!["50".into()]).unwrap(), None);
}

#[test]
fn id_confirmed_for_another_withdrawal_sends_the_first_one_to_a_human() {
    let v = VenueId("one".into());
    let t = terms(&request("one", 5), Decimal::from(5));
    let ids = || vec!["30".to_string()];
    begin(&v, "a", &t);
    assert_eq!(one(&v, "a", &t, ids()).unwrap().as_deref(), Some("30"));
    assert_eq!(claim(&v, "30", "a"), None, "свой ID — не спор");
    let said = claim(&v, "30", "b").expect("чужой владелец — в журнал");
    assert!(said.contains("30") && said.contains("проверьте вручную"), "{said}");
    assert_eq!(one(&v, "a", &t, ids()).unwrap_err().code, ErrorCode::NotApplicable);
    assert_eq!(one(&v, "b", &t, ids()).unwrap().as_deref(), Some("30"));
}

#[tokio::test]
async fn after_restart_ids_from_the_base_are_taken() {
    let sent = |id: &str| -> Transfer { created(VenueId("phemex".into()), request("phemex", 7), id.into()) };
    let way = Direction { asset: request("phemex", 7).asset, buy_on: VenueId("phemex".into()), sell_on: VenueId("kraken".into()), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    let mut deal = Deal::new("d1".into(), way, json!({}), Decimal::ZERO);
    deal.transfers.push(Transfer { status: TransferStatus::Sent, ..sent("40") });
    deal.transfers.push(Transfer { status: TransferStatus::Credited, ..sent("42") });
    owned(&deal);
    Clue { sent: Some(Box::new(sent("41"))), ..Clue::default() }.own("u1");
    let x = Phemex::new("restart").await;
    x.list(vec![row(40, 7, now_ms()), row(41, 7, now_ms())]);
    let p = x.lost(7).await;
    assert_eq!(x.found(7, &p).await, None, "оба вывода — прошлого запуска");
    x.list(vec![row(42, 7, now_ms()), row(41, 7, now_ms())]);
    assert_eq!(x.found(7, &p).await.as_deref(), Some("42"), "запись о приходе вывод не занимает");

    // Вывод без исхода до перезапуска: единственная новая запись может быть его.
    let old = PendingRef { sent_at_s: Some(now_ms() / 1000), ..PendingRef::withdraw("w1_old") };
    Clue { ask: Some(Box::new((request("phemex", 8), old))), ..Clue::default() }.own("u2");
    x.list(vec![row(43, 8, now_ms())]);
    let p = x.lost(8).await;
    assert_eq!(x.found(8, &p).await, None);
}
