//! Файл: tests/phemex_rate_pause_562.rs
//! Что проверяет: решение 562 (Р16, Т3 и Т3в) — пауза Phemex после HTTP 429 по сроку из заголовка
//! x-ratelimit-retry-after* на настоящем транспорте адаптера (venues/phemex/rest.rs → reply.rs → rate_head.rs):
//! запросы идут по HTTP в локальный сервер (образец tests/bingx_rate_pause.rs). Проверяется:
//! - первый обычный ответ пути — одна запись журнала venue.rate_headers с заголовками x-ratelimit-*; второй ответ того
//!   же пути записи не даёт; ответ 429 записи не даёт;
//! - 429 с заголовком N секунд — пауза N с всех запросов (до срока ни один запрос не уходит — счётчик сервера не
//!   растёт), после — уходят;
//! - заголовок не разобран («abc») — пауза venue.rate_limit_pause_ms и текст с сырым значением; заголовка нет — пауза
//!   настройки и текст «заголовка … нет»; только Retry-After — пауза по нему;
//! - venue.rate_limit_reset_max_ms не задана — заголовок не применяется (текст говорит почему); заголовок больше потолка
//!   (120 с > 60000 мс, значение задаёт тест) — пауза потолка (последним шагом: пауза общая на процесс).
//!
//! Данные: тело 429 — записанный ответ depositHist 15.12 22:30:36 UTC (tests/data/phemex_deposit_2026-12-15/
//! depositHist_429.json: {"code":"39995","msg":"Too many requests."}, код строкой); заголовков сырой журнал не хранит —
//! имена заголовков из документации Phemex (#rate-limits), число секунд и значения задаёт тест (М). Тело обычного
//! ответа — формат {code, msg, data} (#rest-response-format). Моков логики нет.
//! Один тест на файл: пауза и отметки путей общие на процесс (один адаптер Phemex, reply.rs, rate_head.rs).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::phemex (ctx, rest, reply), arb::settings, arb::storage, arb::secrets, arb::gateway.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::gateway::errors::ErrorCode;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::phemex::{ctx::Ctx, reply, rest};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;

const PRODUCTS: &str = "/public/products";
const PLUS: &str = "/public/products-plus";
/// Обычный ответ: формат {code, msg, data} (#rest-response-format).
const BODY_OK: &str = r#"{"code":0,"msg":"","data":{}}"#;

/// Тело 429 — записанный ответ (поле m строки сырого журнала).
fn body_429() -> String {
    let raw = std::fs::read_to_string("tests/data/phemex_deposit_2026-12-15/depositHist_429.json")
        .unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    v["m"].as_str().unwrap().to_string()
}

/// Разовый план ответа: путь, статус, дополнительные строки заголовков.
type Plan = Arc<Mutex<Vec<(&'static str, u16, String)>>>;

/// Счётчики запросов по путям.
#[derive(Clone, Default)]
struct Hits(Arc<Mutex<Vec<String>>>);

impl Hits {
    fn of(&self, path: &str) -> usize {
        self.0.lock().unwrap().iter().filter(|p| *p == path).count()
    }
}

/// Локальный сервер Phemex. Возвращает: адрес, план, счётчики.
async fn serve() -> (String, Plan, Hits) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let plan: Plan = Default::default();
    let hits = Hits::default();
    let (p, h) = (plan.clone(), hits.clone());
    let limited = body_429();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let (p, h, limited) = (p.clone(), h.clone(), limited.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                let k = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..k]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("");
                let path = path.split('?').next().unwrap_or("").to_string();
                h.0.lock().unwrap().push(path.clone());
                let rule = {
                    let mut p = p.lock().unwrap();
                    p.iter()
                        .position(|(x, _, _)| *x == path)
                        .map(|i| p.remove(i))
                };
                let (code, extra, body) = match rule {
                    Some((_, st, extra)) => (st, extra, limited),
                    None => (
                        200,
                        "x-ratelimit-remaining: 99\r\nx-ratelimit-capacity: 100\r\n".to_string(),
                        BODY_OK.to_string(),
                    ),
                };
                let r = format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(r.as_bytes()).await;
            });
        }
    });
    (addr, plan, hits)
}

/// Окружение адаптера Phemex на SQLite во временной папке.
async fn start() -> (Ctx, Store, Plan, Hits) {
    let d = std::env::temp_dir().join(format!("arb-phemex-429-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let (url, plan, hits) = serve().await;
    let g = |k: &str, v: Value| (k.to_string(), Scope::Global, v);
    for (k, sc, v) in [
        g("http.timeout_ms", json!(5000)),
        g("http.body_idle_ms", json!(5000)),
        g("http.total_ms", json!(10000)),
        g("http.max_body_bytes", json!(1_000_000)),
        (
            "venue.rest_url".to_string(),
            Scope::Venue("phemex".into()),
            json!(url),
        ),
    ] {
        settings.set(&k, sc, Some(v), "тест").await.unwrap();
    }
    let ctx = Ctx {
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
        raw: RawLog::start(d.join("raw"), settings.clone()),
    };
    (ctx, settings, plan, hits)
}

/// Сколько записей журнала venue.rate_headers про путь (запись уходит отдельной задачей — короткое ожидание).
async fn noted(ctx: &Ctx, path: &str) -> usize {
    tokio::time::sleep(Duration::from_millis(200)).await;
    let all = ctx.journal.list(500, None).await.unwrap();
    let part = format!("ответа {path} (");
    all.iter()
        .filter(|e| e.kind == "venue.rate_headers" && e.message.contains(&part))
        .count()
}

/// 429 на путь один раз, с дополнительными заголовками.
fn add(plan: &Plan, p: &'static str, extra: &str) {
    plan.lock().unwrap().push((p, 429, extra.to_string()));
}

#[tokio::test]
async fn pause_by_reset_header() {
    let (ctx, s, plan, hits) = start().await;

    // Т3в: первый обычный ответ пути — одна запись заголовков; второй — нет.
    rest::public(&ctx, PRODUCTS, vec![], false).await.unwrap();
    rest::public(&ctx, PRODUCTS, vec![], false).await.unwrap();
    assert_eq!(noted(&ctx, PRODUCTS).await, 1);

    // Потолок venue.rate_limit_reset_max_ms не задан — заголовок не применяется (паузы нет: не задана и
    // venue.rate_limit_pause_ms), текст говорит почему.
    add(&plan, PLUS, "x-ratelimit-retry-after: 1\r\n");
    let e = rest::public(&ctx, PLUS, vec![], false).await.unwrap_err();
    assert!(
        e.message.contains(
            "x-ratelimit-retry-after=1 не применён: venue.rate_limit_reset_max_ms не задана"
        ),
        "{}",
        e.message
    );
    assert!(reply::pause_left_ms() <= 0, "паузы нет");
    let sc = Scope::Venue("phemex".into());
    s.set(
        "venue.rate_limit_reset_max_ms",
        sc,
        Some(json!(60_000)),
        "тест",
    )
    .await
    .unwrap();

    // 429 с заголовком 1 с: пауза всех запросов; другой путь не уходит до срока; 429 записи заголовков не даёт.
    add(&plan, PLUS, "x-ratelimit-retry-after: 1\r\n");
    let e = rest::public(&ctx, PLUS, vec![], false).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    assert!(
        e.message
            .contains("пауза 1 с по заголовку x-ratelimit-retry-after=1"),
        "{}",
        e.message
    );
    assert_eq!(noted(&ctx, PLUS).await, 0, "ответ 429 записи не даёт");
    let e = rest::public(&ctx, PRODUCTS, vec![], false)
        .await
        .unwrap_err();
    assert!(e.message.contains("пауза после HTTP 429"), "{}", e.message);
    assert_eq!(hits.of(PRODUCTS), 2, "до срока запрос не ушёл");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    rest::public(&ctx, PRODUCTS, vec![], false).await.unwrap();
    assert_eq!(hits.of(PRODUCTS), 3);
    rest::public(&ctx, PLUS, vec![], false).await.unwrap();
    assert_eq!(
        noted(&ctx, PLUS).await,
        1,
        "первый обычный ответ пути после 429"
    );

    // Заголовок не разобран — пауза настройки и сырое значение в тексте.
    let sc = Scope::Venue("phemex".into());
    s.set("venue.rate_limit_pause_ms", sc, Some(json!(1200)), "тест")
        .await
        .unwrap();
    add(&plan, PRODUCTS, "x-ratelimit-retry-after: abc\r\n");
    let e = rest::public(&ctx, PRODUCTS, vec![], false)
        .await
        .unwrap_err();
    assert!(
        e.message
            .contains("пауза 1200 мс (venue.rate_limit_pause_ms)"),
        "{}",
        e.message
    );
    assert!(
        e.message
            .contains("x-ratelimit-retry-after=abc не разобран"),
        "{}",
        e.message
    );
    tokio::time::sleep(Duration::from_millis(1300)).await;

    // Заголовка нет — пауза настройки, текст «нет».
    add(&plan, PRODUCTS, "");
    let e = rest::public(&ctx, PRODUCTS, vec![], false)
        .await
        .unwrap_err();
    assert!(
        e.message
            .contains("заголовка x-ratelimit-retry-after* в ответе нет"),
        "{}",
        e.message
    );
    tokio::time::sleep(Duration::from_millis(1300)).await;

    // Только Retry-After — по нему.
    add(&plan, PRODUCTS, "retry-after: 1\r\n");
    let e = rest::public(&ctx, PRODUCTS, vec![], false)
        .await
        .unwrap_err();
    assert!(
        e.message.contains("пауза 1 с по Retry-After"),
        "{}",
        e.message
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;

    // Больше потолка venue.rate_limit_reset_max_ms (60000) — пауза потолка (последним: пауза общая на процесс).
    add(&plan, PRODUCTS, "x-ratelimit-retry-after: 120\r\n");
    let e = rest::public(&ctx, PRODUCTS, vec![], false)
        .await
        .unwrap_err();
    assert!(
        e.message
            .contains("пауза 60000 мс (потолок venue.rate_limit_reset_max_ms)"),
        "{}",
        e.message
    );
    let left = reply::pause_left_ms();
    assert!(left > 55_000 && left <= 60_000, "{left}");
}
