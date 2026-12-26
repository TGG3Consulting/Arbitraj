//! Файл: tests/bingx_rate_block_684.rs
//! Что делает: решение 684 — BingX понимает новый текст 100410 и ждёт срок, а не шлёт дальше. Настоящий транспорт
//! адаптера (venues/bingx/rest.rs) и локальный HTTP-сервер. Тексты ошибок записаны: новый — журнал бота 26.12.2026
//! (tests/data/bingx_100410_2026-12-26: текст из журнала бота, тело ответа целиком не записано), «rate limited» без
//! метки — 04.12.2026. HTTP-статус, обёртка {code, msg} и короткий Retry-After — проверка механизма, составлено по
//! документации (error-codes.md, rate-limits.md). Проверяется:
//! - новый текст закрывает только свой путь, второй запрос не уходит, в журнале одна запись Warn;
//! - Retry-After «эпоха вместо секунд» — не дольше 305 с, и вместе с HTTP 429;
//! - ожидание паузы — до подписи: timestamp свежий; ключ, сменённый за это время, запрос не подпишет;
//! - готовый (рыночный) ордер паузу не ждёт и не уходит; прочие запросы с терпением — ждут, как раньше;
//! - пауза ставок не теряется, в том числе при пересборке подписки.
//!
//! Паузы — общие на процесс по пути, поэтому у каждого теста свои пути.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bingx, arb::gateway::{patience, cash_signer}.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::core::types::{Asset, Side, TradeRequest, VenueId};
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::gateway::{cash_signer, patience};
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::{Journal, Level};
use arb::storage::raw_log::RawLog;
use arb::venues::bingx::errors::Op;
use arb::venues::bingx::order_rules::Prepared;
use arb::venues::bingx::symbols::Symbols;
use arb::venues::bingx::{ctx::Ctx, fees::Fees, market_sell, rate_pause, rest, trade};
use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use zeroize::Zeroizing;

const WITHDRAW: &str = "/openApi/wallets/v1/capital/withdraw/apply";
const BALANCE: &str = "/openApi/spot/v1/account/balance";
const ORDER: &str = "/openApi/spot/v1/trade/order";
const RATES: &str = "/openApi/spot/v1/user/commissionRate";
const SYMBOLS: &str = "/openApi/spot/v1/common/symbols";
const DEPOSITS: &str = "/openApi/api/v3/capital/deposit/hisrec";
const DEPTH: &str = "/openApi/spot/v1/market/depth";
/// Записанный текст без метки (04.12.2026, id 26462316).
const NO_MARK: &str = r#"{"code":100410,"msg":"rate limited"}"#;
const EMPTY: &str = r#"{"code":0,"msg":"","data":{}}"#;
/// Поля ответа — таблица «Query Commission Rate» документации (spot-trade/api-reference.md).
const RATES_DOC: &str = r#"{"code":0,"msg":"","data":{"symbol":"CAKE-USDT","makerCommissionRate":"0.001","takerCommissionRate":"0.001"}}"#;
const NEW: &str = include_str!("data/bingx_100410_2026-12-26/journal.jsonl");
const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Ответ сервера: (статус, Retry-After, тело).
type Answer = (u16, Option<u64>, String);

/// Локальный сервер: ответы по путям (очередь, последний повторяется) и принятые строки запроса.
#[derive(Clone, Default)]
struct Server {
    plan: Arc<Mutex<HashMap<&'static str, Vec<Answer>>>>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Ответы пути по порядку.
    fn on(&self, path: &'static str, answers: Vec<Answer>) {
        self.plan.lock().unwrap().insert(path, answers);
    }

    /// Строки запроса (путь?параметры), пришедшие на путь.
    fn of(&self, path: &str) -> Vec<String> {
        let all = self.seen.lock().unwrap();
        all.iter()
            .filter(|u| u.split('?').next() == Some(path))
            .cloned()
            .collect()
    }

    /// Ответ на строку запроса.
    fn answer(&self, uri: &str) -> Answer {
        self.seen.lock().unwrap().push(uri.to_string());
        let path = uri.split('?').next().unwrap_or("");
        let mut plan = self.plan.lock().unwrap();
        match plan.get_mut(path) {
            Some(q) if q.len() > 1 => q.remove(0),
            Some(q) => q[0].clone(),
            None => (404, None, "{}".into()),
        }
    }

    /// Запуск. Возвращает адрес.
    async fn start(&self) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let me = self.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let me = me.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16 * 1024];
                    let k = s.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..k]).to_string();
                    let uri = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (code, after, body) = me.answer(&uri);
                    let extra = after.map_or(String::new(), |s| format!("retry-after: {s}\r\n"));
                    let r = format!(
                        "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(r.as_bytes()).await;
                });
            }
        });
        addr
    }
}

/// Окружение адаптера BingX на SQLite во временной папке, ключи «k» / «s». venue.fee_retry_s не задана.
async fn start(name: &str) -> (Ctx, Server) {
    let d = std::env::temp_dir().join(format!("arb-bingx-684-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let server = Server::default();
    let url = server.start().await;
    let g = |k: &str, v: Value| (k.to_string(), Scope::Global, v);
    let b = |k: &str, v: Value| (k.to_string(), Scope::Venue("bingx".into()), v);
    for (k, sc, v) in [
        g("http.timeout_ms", json!(5000)),
        g("http.body_idle_ms", json!(5000)),
        g("http.total_ms", json!(10000)),
        g("http.max_body_bytes", json!(1_000_000)),
        b("venue.rest_url", json!(url)),
        b("venue.recv_window_ms", json!(5000)),
        b("venue.order_poll_ms", json!(50)),
        b("venue.order_final_wait_ms", json!(300)),
        b("venue.fee_cache_s", json!(3600)),
        b("venue.fee_requests_per_sec", json!(2)),
    ] {
        settings.set(&k, sc, Some(v), "тест").await.unwrap();
    }
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    vault.create(pw(), KDF).await.unwrap();
    for (n, v) in [("bingx.api_key", "k"), ("bingx.api_secret", "s")] {
        let v = Some(Zeroizing::new(v.to_string()));
        vault.change(pw(), n, v, KDF).await.unwrap();
    }
    let ctx = Ctx {
        settings: settings.clone(),
        vault,
        http: reqwest::Client::new(),
        journal,
        raw: RawLog::start(d.join("raw"), settings),
        taps: Default::default(),
    };
    (ctx, server)
}

fn pw() -> Zeroizing<String> {
    Zeroizing::new("pw".to_string())
}

/// Обёртка {code, msg} с записанным новым текстом (id строки файла).
fn recorded(id: u64) -> String {
    let row = NEW
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|r| r["id"] == id)
        .unwrap();
    json!({ "code": 100410, "msg": row["message"] }).to_string()
}

async fn get(ctx: &Ctx, path: &str) -> GatewayResult<Value> {
    rest::signed(ctx, Method::GET, path, vec![], Op::Other).await
}

/// Тексты записей Warn о лимите в журнале.
async fn warned(ctx: &Ctx) -> Vec<String> {
    let all = ctx.journal.list(500, None).await.unwrap();
    all.into_iter()
        .filter(|e| e.kind == "venue.rate_limit" && e.level == Level::Warn)
        .map(|e| e.message)
        .collect()
}

/// Живой случай 26.12.2026: третий вывод отказан на 300 с. Метка из записи для часов теста — в прошлом: срок из «(in 300s)».
#[tokio::test]
async fn new_text_closes_only_its_path() {
    let (ctx, srv) = start("new").await;
    srv.on(WITHDRAW, vec![(200, None, recorded(1))]);
    let send = || rest::signed(&ctx, Method::POST, WITHDRAW, vec![], Op::Withdraw);
    let e = send().await.unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    let left = rate_pause::pause_left_ms(WITHDRAW);
    assert!((280_000..=305_000).contains(&left), "{left}");
    for _ in 0..3 {
        let e = send().await.unwrap_err();
        assert_eq!(e.code, ErrorCode::RateLimited);
        assert!(e.message.contains("закрыт биржей"), "{}", e.message);
    }
    assert_eq!(srv.of(WITHDRAW).len(), 1, "во время блокировки не шлём");
    assert!(
        rate_pause::pause_left_ms("/openApi/spot/v1/trade/query") <= 0,
        "другой путь открыт"
    );
    let w = warned(&ctx).await;
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("HTTP 200, Retry-After: нет"), "{}", w[0]);
}

/// Retry-After «эпоха вместо секунд»: и блокировка 100410, и пауза 429 — не дольше 305 с.
#[tokio::test]
async fn huge_retry_after_is_capped() {
    let (ctx, srv) = start("cap").await;
    srv.on(SYMBOLS, vec![(429, Some(1_797_415_006), NO_MARK.into())]);
    let e = rest::public(&ctx, SYMBOLS, vec![]).await.unwrap_err();
    assert!(
        e.message.contains("305000 мс (Retry-After)"),
        "{}",
        e.message
    );
    let left = rate_pause::pause_left_ms(SYMBOLS);
    assert!((280_000..=305_000).contains(&left), "{left}");
}

/// Терпеливый запрос ждёт до подписи: timestamp — после конца паузы. Без терпения — отказ сразу. Публичный — тоже ждёт.
#[tokio::test]
async fn signature_is_made_after_the_wait() {
    let (ctx, srv) = start("sign").await;
    let answers = || vec![(200, Some(2), NO_MARK.into()), (200, None, EMPTY.into())];
    srv.on(BALANCE, answers());
    let t0 = chrono::Utc::now().timestamp_millis();
    get(&ctx, BALANCE).await.unwrap_err();
    let e = get(&ctx, BALANCE).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited);
    assert_eq!(srv.of(BALANCE).len(), 1, "автоматика не ждёт и не шлёт");
    let long = Duration::from_secs(20);
    patience::scope(long, get(&ctx, BALANCE)).await.unwrap();
    let seen = srv.of(BALANCE);
    assert_eq!(seen.len(), 2);
    let stamp: i64 = seen[1]
        .split(['?', '&'])
        .find_map(|p| p.strip_prefix("timestamp="))
        .unwrap()
        .parse()
        .unwrap();
    // Пауза 2 с началась не раньше t0; 100 мс — на подстройку часов машины.
    assert!(stamp >= t0 + 1_900, "подпись старая: {}", stamp - t0);

    srv.on(DEPTH, answers());
    rest::public(&ctx, DEPTH, vec![]).await.unwrap_err();
    patience::scope(long, rest::public(&ctx, DEPTH, vec![]))
        .await
        .unwrap();
    assert_eq!(srv.of(DEPTH).len(), 2);
}

/// Ключ сменили, пока запрос ждал: в области проверенного счёта — отказ, запроса нет.
#[tokio::test]
async fn key_changed_during_the_wait_is_refused() {
    let (ctx, srv) = start("key").await;
    srv.on(
        DEPOSITS,
        vec![(200, Some(2), NO_MARK.into()), (200, None, EMPTY.into())],
    );
    get(&ctx, DEPOSITS).await.unwrap_err();
    let print = hex::encode(Sha256::digest(b"k"));
    let wait = patience::scope(Duration::from_secs(20), get(&ctx, DEPOSITS));
    let other = Some(Zeroizing::new("other".to_string()));
    let (r, changed) = tokio::join!(
        cash_signer::scope(print, wait),
        ctx.vault.change(pw(), "bingx.api_key", other, KDF)
    );
    changed.unwrap();
    let e = r.unwrap_err();
    assert_eq!(e.code, ErrorCode::NotConfigured, "{}", e.message);
    assert_eq!(srv.of(DEPOSITS).len(), 1, "чужим ключом не отправлено");
}

/// Рыночный ордер во время паузы: отказ сразу даже с терпением, ордера нет. Обычный запрос того же пути — ждёт и уходит.
#[tokio::test]
async fn market_order_never_waits() {
    let (ctx, srv) = start("market").await;
    srv.on(
        ORDER,
        vec![(200, Some(3), NO_MARK.into()), (200, None, EMPTY.into())],
    );
    let plain = || rest::signed(&ctx, Method::POST, ORDER, vec![], Op::Trade);
    plain().await.unwrap_err();
    let qty = Decimal::from(115);
    let p = Prepared {
        symbol: "NEMS-USDT".into(),
        qty,
        price: Decimal::new(1557, 4),
        params: market_sell::params("NEMS-USDT", qty, "t684"),
        client_id: "t684".into(),
    };
    let req = TradeRequest {
        venue: VenueId("bingx".into()),
        asset: Asset {
            chain: None,
            ticker: "NEMS".into(),
            contract: None,
        },
        side: Side::Sell,
        qty,
        worst_price: Decimal::new(1557, 4),
        deal_id: "t684".into(),
        route: None,
        exit_position: true,
        remeasure: None,
    };
    let long = Duration::from_secs(20);
    let symbols = Symbols::default();
    let e = patience::scope(long, trade::trade(&ctx, &symbols, req, Some(p)))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    assert!(rate_pause::pause_left_ms(ORDER) > 0, "конца паузы не ждали");
    assert_eq!(srv.of(ORDER).len(), 1, "ордер не ушёл");
    patience::scope(long, plain()).await.unwrap();
    assert_eq!(srv.of(ORDER).len(), 2);
}

/// Ставки: путь закрыт, подписку пересобрали (новый круг) — первый же отказ приходит без запроса и без метки в тексте.
/// venue.fee_retry_s не задана: раньше круг прерывался до venue.fee_cache_s (час), теперь ставка приходит сразу после паузы.
#[tokio::test]
async fn fee_pause_survives_resubscribe() {
    let (ctx, srv) = start("fees").await;
    srv.on(
        RATES,
        vec![
            (200, Some(2), NO_MARK.into()),
            (200, None, RATES_DOC.into()),
        ],
    );
    let fees = Fees::default();
    let run = || {
        tokio::spawn(
            fees.clone()
                .refresh_loop(ctx.clone(), vec!["CAKE-USDT".into()]),
        )
    };
    let first = run();
    until(|| rate_pause::pause_left_ms(RATES) > 0).await;
    first.abort();
    let second = run();
    until(|| fees.get(&ctx, "CAKE-USDT").is_ok()).await;
    second.abort();
    assert_eq!(srv.of(RATES).len(), 2, "во время паузы не спрашивали");
}

/// Ждёт условие не дольше 20 с.
async fn until(ok: impl Fn() -> bool) {
    for _ in 0..2_000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались");
}
