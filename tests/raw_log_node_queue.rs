//! Файл: tests/raw_log_node_queue.rs
//! Что делает: этап 2 полного цикла (решение владельца 03.12.2026) — запись ответов узла в сырой журнал не ждёт:
//! очередь полна (raw.queue_max) — запись теряется, потеря считается по площадке и виду «node_rpc», вызов возвращается
//! сразу; сообщения площадок (вид «msg») считаются отдельно; raw.queue_max не задана — не пишется и не теряется.
//! Проверка на структуре (журнал без потока записи — очередь только копится), без рыночных данных: тело запроса —
//! JSON-RPC eth_blockNumber по спецификации, ответ — его форма. Настоящая SQLite настроек во временной папке.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::storage (db, journal, raw_log), arb::settings (store, scope).

use std::time::{Duration, Instant};

use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::{KIND_MSG, KIND_NODE, RawLog};
use serde_json::json;
use tokio::sync::broadcast;

#[tokio::test(flavor = "multi_thread")]
async fn full_queue_loses_without_waiting() {
    let d = std::env::temp_dir().join(format!("arb-rawq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal).await.unwrap();
    let raw = RawLog::without_writer(settings.clone());
    let req = || json!({"jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": []});

    // raw.queue_max не задана — не пишется и не теряется.
    assert!(
        raw.write_node("bsc_dex", "http", req(), "{}".into())
            .is_none()
    );
    assert_eq!(raw.lost_of("bsc_dex", KIND_NODE), 0);

    settings
        .set("raw.queue_max", Scope::Global, Some(json!(2)), "тест")
        .await
        .unwrap();
    // Две записи встают в очередь, дальше — потери, счёт по площадке и виду.
    assert!(
        raw.write_node("bsc_dex", "http", req(), "{}".into())
            .is_none()
    );
    assert!(
        raw.write_node("bsc_dex", "http", req(), "{}".into())
            .is_none()
    );
    let started = Instant::now();
    assert_eq!(
        raw.write_node("bsc_dex", "http", req(), "{}".into()),
        Some(1)
    );
    assert_eq!(
        raw.write_node("bsc_dex", "http", req(), "{}".into()),
        Some(2)
    );
    assert_eq!(
        raw.write_node("base_dex", "http", req(), "{}".into()),
        Some(1)
    );
    // Вызов не ждёт (никакого ожидания диска или места в очереди): три потери — заведомо быстрее секунды.
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(raw.lost_of("bsc_dex", KIND_NODE), 2);
    assert_eq!(raw.lost_of("base_dex", KIND_NODE), 1);
    assert_eq!(raw.lost_of("bsc_dex", KIND_MSG), 0);

    let st = raw.stats_json();
    assert_eq!(st["queued"], 2);
    assert_eq!(st["node_enqueue"]["count"], 2);
    assert_eq!(st["lost"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&d);
}
