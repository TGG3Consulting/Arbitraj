//! Файл: tests/nocex_579_halted.rs
//! Что делает: решение 579, этап 1, Н4 проекта (рев.6, заметки судьи — таблица nocex/design-table.md) — ядерная часть:
//! задачи кошельков Площадки при каждом переходе П ↔ Р заново шлют ядру WalletQueue Halted остановленной очереди
//! (bd/resubscribe_wallets.rs:36-52). Ядро на повтор того же состояния тревоги не повторяет: рынок ядра хранит
//! прежнее состояние (prev = Halted, core/market_state.rs:228-238), core/queue_notify.rs:80 шлёт send.queue_halted только
//! при смене на Halted (`!was_halted`). Тот же путь, что core/tick.rs:170 → tick_slow.rs: apply → wallet_queue.
//! Наблюдение — журнал: событие send.queue_halted выключено (notify.event.enabled = нет), поэтому каждое уведомление,
//! дошедшее до отправки, пишет ОДНУ запись журнала с видом send.queue_halted (notify/journal_off.rs, через glue.rs
//! send_batch → deliver). Два Halted подряд — одна запись.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (Core, market_state, queue_notify, touched), notify (Notifier), settings, storage.

use arb::core::Core;
use arb::core::deps::Deps;
use arb::core::touched::Touched;
use arb::core::types::{DexAccountId, VenueId, WalletQueue, WalletQueueState};
use arb::gateway::events::MarketEvent;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use serde_json::json;
use tokio::sync::broadcast;

/// Ядро без площадок в шлюзе; событие send.queue_halted выключено. Ошибок нет.
async fn start() -> Core {
    let d = std::env::temp_dir().join(format!("arb-579-halted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        journal: journal.clone(),
    };
    let off = Scope::Event("send.queue_halted".into());
    settings
        .set("notify.event.enabled", off, Some(json!(false)), "тест")
        .await
        .unwrap();
    Core::start(Deps {
        gw: Registry::new(),
        settings,
        journal,
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: d.to_path_buf(),
    })
    .await
}

/// Сколько записей журнала вида send.queue_halted (повторы решения 155 — тоже). Ошибок нет.
async fn halted_records(core: &Core) -> usize {
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.iter()
        .filter(|e| e.kind == "send.queue_halted")
        .map(|e| e.repeats.unwrap_or(1) as usize)
        .sum()
}

#[tokio::test]
async fn repeated_halted_alerts_once() {
    let core = start().await;
    let halted = WalletQueueState::Halted {
        reason: "исход транзакции неизвестен".into(),
        nonce: Some(7),
        hash: None,
        since: chrono::Utc::now(),
    };
    let mut prevs = Vec::new();
    for _ in 0..2 {
        let ev = MarketEvent::WalletQueue(WalletQueue {
            venue: VenueId("bsc_dex".into()),
            account: Some(DexAccountId("w1".into())),
            state: halted.clone(),
            nonce_taken: None,
            note: None,
            overdue: false,
            stall: None,
            resolved: None,
        });
        let touched = core.inner.market.write().unwrap().apply(ev);
        let Touched::WalletQueue { queue, prev } = touched else {
            panic!("ожидалось WalletQueue");
        };
        prevs.push(prev.clone());
        arb::core::queue_notify::wallet_queue(&core, queue, prev).await;
    }
    assert!(prevs[0].is_none());
    assert_eq!(prevs[1], Some(halted));
    let mut n = 0;
    for _ in 0..50 {
        n = halted_records(&core).await;
        if n > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(n, 1);
    assert_eq!(
        halted_records(&core).await,
        1,
        "повтор Halted — без второй тревоги"
    );
}
