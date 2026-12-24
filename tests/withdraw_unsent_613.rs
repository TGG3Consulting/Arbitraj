//! Файл: tests/withdraw_unsent_613.rs
//! Что проверяет: решение 613 (п. 3) — сбой чтения ДО запроса вывода не называется «вывод мог уйти». Настоящие адаптеры HTX,
//! Kraken, OKX, Bitget, KuCoin и локальный сервер, который на всё отвечает не-JSON (сбой, а не запись биржи):
//! - чтение перед выводом (сети, метод, свободное на счёте вывода) не удалось — запроса вывода нет, код ошибки прежний,
//!   правило шлюза решает по нему, как раньше, а ядро знает «вывод не ушёл»;
//! - тот же ответ на сам вывод (Bitget, KuCoin) — «исход неизвестен», как раньше.
//!
//! И таблица «ордер точно ничего не исполнил» (п. 2, core/op_error.rs order_unsent — «Купить газ»).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::{htx, kraken, okx, bitget, kucoin}, arb::gateway, arb::core::op_error.

use std::sync::{Arc, Mutex};

use arb::core::op_error::OpError;
use arb::core::types::{Asset, VenueId, WithdrawRequest};
use arb::gateway::contract::Venue;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::fund_book::{self, Key, Step};
use arb::gateway::fund_book_scope::{Scope as Owner, scope};
use arb::gateway::rules::retry_allowed;
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::{bitget, htx, kraken, kucoin, okx};
use rust_decimal::Decimal;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use zeroize::Zeroizing;

const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};
const VENUES: [&str; 5] = ["htx", "kraken", "okx", "bitget", "kucoin"];

type Seen = Arc<Mutex<Vec<String>>>;

/// Сервер: на любой запрос — HTTP 200 и не-JSON. Возвращает: адрес, первые строки запросов.
async fn serve() -> (String, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let seen = Seen::default();
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 16 * 1024];
            let n = s.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_string();
            log.lock().unwrap().push(head);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\noops").await;
        }
    });
    (url, seen)
}

/// Адаптер на сервере, который отвечает не-JSON.
async fn venue(id: &'static str) -> (Arc<dyn Venue>, Seen) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("arb-unsent-613-{id}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let (url, seen) = serve().await;
    let own = Scope::Venue(id.into());
    for (k, sc, v) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("venue.rest_url", own.clone(), json!(url)),
        ("venue.bsc_network", own.clone(), json!("BEP20")),
        ("venue.history_window_s", own.clone(), json!(3600)),
        ("venue.api_key_version", own, json!("3")),
    ] {
        settings.set(k, sc, Some(v), "тест").await.unwrap();
    }
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let pw = || Zeroizing::new("pw".to_string());
    vault.create(pw(), KDF).await.unwrap();
    // Секрет Kraken — base64; остальным подходит любая строка.
    for (name, v) in [("api_key", "k"), ("api_secret", "c2VjcmV0"), ("api_passphrase", "p")] {
        if name == "api_passphrase" && ["kraken", "htx"].contains(&id) {
            continue;
        }
        let v = Zeroizing::new(v.to_string());
        vault.change(pw(), &format!("{id}.{name}"), Some(v), KDF).await.unwrap();
    }
    let raw = RawLog::start(d.join("raw"), settings.clone());
    let http = reqwest::Client::new();
    let v: Arc<dyn Venue> = match id {
        "htx" => Arc::new(htx::Htx::new(htx::ctx::Ctx { settings, vault, http, journal, raw })),
        "kraken" => Arc::new(kraken::Kraken::new(kraken::ctx::Ctx::new(settings, vault, http, journal, raw))),
        "okx" => Arc::new(okx::Okx::new(okx::ctx::Ctx { settings, vault, http, journal, raw })),
        "bitget" => Arc::new(bitget::Bitget::new(bitget::ctx::Ctx { settings, vault, http, journal, raw })),
        _ => {
            let taps = Default::default();
            Arc::new(kucoin::Kucoin::new(kucoin::ctx::Ctx { settings, vault, http, journal, raw, taps }))
        }
    };
    (v, seen)
}

/// Вывод 58.84 USDT — число из записанного перевода решения 587. own — сколько своего на счёте вывода по книге.
async fn withdraw(id: &'static str, own: Decimal) -> (GatewayError, Vec<String>) {
    let (v, seen) = venue(id).await;
    let relay = format!("u613{id}{own}");
    if own > Decimal::ZERO {
        let key = Key { relay: relay.clone(), venue: id.into(), ticker: "USDT".into() };
        let step = Step::OnWithdrawAcc { amount: own, op_id: "op".into(), at: 0 };
        fund_book::set(&key, |_| Some(step)).unwrap();
    }
    let req = WithdrawRequest {
        venue: VenueId(id.into()),
        asset: Asset { chain: None, ticker: "USDT".into(), contract: None },
        network: "BEP20".into(),
        address: "0x7f179f0808d7c43f750d154e026c07c069ae97ba".into(),
        amount: Decimal::new(5884, 2),
        deal_id: relay.clone(),
    };
    let e = scope(Owner { relay, reserved: Decimal::ZERO }, v.withdraw(req)).await;
    let seen = seen.lock().unwrap().clone();
    (e.expect_err("сервер отвечает не-JSON"), seen)
}

#[tokio::test]
async fn failed_read_before_withdrawal_is_not_a_lost_withdrawal() {
    for id in VENUES {
        // У Bitget и KuCoin чтение перед выводом есть, когда по книге свои деньги уже на счёте вывода.
        let own = if ["bitget", "kucoin"].contains(&id) { Decimal::new(5884, 2) } else { Decimal::ZERO };
        let (e, seen) = withdraw(id, own).await;
        assert!(!seen.is_empty() && seen.iter().all(|l| l.starts_with("GET ")), "{id}: только чтение: {seen:?}");
        assert_eq!(e.code, ErrorCode::BadResponse, "{id}: код прежний: {}", e.message);
        assert!(e.unsent && retry_allowed(e.code), "{id}: правило шлюза — как раньше");
        let op = OpError::from(&e);
        assert!(op.withdraw_unsent() && !op.outcome_unknown(), "{id}: {op}");
    }
}

#[tokio::test]
async fn same_answer_to_the_withdrawal_itself_stays_unknown() {
    for id in ["bitget", "kucoin"] {
        let (e, seen) = withdraw(id, Decimal::ZERO).await;
        assert!(seen[0].starts_with("POST "), "{id}: первый запрос — вывод: {seen:?}");
        assert_eq!((e.code, e.unsent), (ErrorCode::OutcomeUnknown, false), "{id}: {}", e.message);
        assert!(!OpError::from(&e).withdraw_unsent(), "{id}");
    }
}

#[test]
fn unknown_outcome_is_never_marked_unsent() {
    let e = |code| GatewayError::new(code, None, "ответ").before_send();
    assert!(e(ErrorCode::Timeout).unsent);
    assert!(!e(ErrorCode::OutcomeUnknown).unsent);
}

#[test]
fn order_is_unsent_only_when_nothing_was_executed() {
    let unsent = |code| OpError::from(&GatewayError::new(code, None, "ответ")).order_unsent();
    for code in [ErrorCode::OrderRejected, ErrorCode::InsufficientBalance, ErrorCode::OrderNotFilled, ErrorCode::RateLimited] {
        assert!(unsent(code), "{code:?}: USDT на месте");
    }
    for code in [
        ErrorCode::OutcomeUnknown,
        ErrorCode::Timeout,
        ErrorCode::BadResponse,
        ErrorCode::Unreachable,
        ErrorCode::PartialFill,
        ErrorCode::Internal,
    ] {
        assert!(!unsent(code), "{code:?}: ордер мог исполниться");
    }
    assert!(OpError::from("ошибка до ордера".to_string()).order_unsent());
}
