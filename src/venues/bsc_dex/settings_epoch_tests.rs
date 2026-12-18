//! Файл: venues/bsc_dex/settings_epoch_tests.rs
//! Что делает: тесты settings_epoch.rs на настоящем хранилище настроек (SQLite, Store::load), без моков: сдвиг
//! поколения настроек между чтениями — StaleData «повтор»; без сдвига — Ok; страховка settle проверки пачки пулов —
//! Rejected → Failed только при сдвиге. Окружение адаптера для тестов — ctx (им пользуется и integral_size_tests.rs).
//! Кто вызывает: cargo test (settings_epoch.rs, mod tests).
//! От чего зависит: settings_epoch.rs, ctx.rs, settings/store.rs, storage (db, journal, raw_log), secrets.

use serde_json::json;
use tokio::sync::broadcast;

use crate::gateway::errors::ErrorCode;
use crate::settings::scope::Scope;
use crate::settings::store::Store;
use crate::storage::{db::Db, journal::Journal, raw_log::RawLog};

use super::super::ctx::{Ctx, Place};
use super::super::pools::verify::Verdict;
use super::{MOVED, check, settle};

/// Что делает: окружение адаптера DEX (площадка bsc_dex) на настоящей SQLite в своей папке (pid + счётчик).
/// Принимает: имя теста. Возвращает: окружение. Паника — SQLite не открылась (это тест).
pub(crate) async fn ctx(name: &str) -> Ctx {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "arb-epoch-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    Ctx {
        raw: RawLog::start(dir.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: crate::secrets::Vault::locked(dir.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    }
}

/// Что делает: сдвигает поколение настроек настоящей записью (dex.verify_retry_s площадки bsc_dex).
/// Принимает: окружение, значение. Паника — запись не прошла (это тест).
pub(crate) async fn shift(c: &Ctx, secs: u64) {
    c.settings
        .set(
            "dex.verify_retry_s",
            Scope::Venue("bsc_dex".into()),
            Some(json!(secs)),
            "тест",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn shift_during_read_is_retry_not_refusal() {
    let c = ctx("check").await;
    let before = c.settings.generation();
    assert!(check(&c, before).is_ok(), "без изменений — Ok");
    shift(&c, 5).await;
    let e = check(&c, before).unwrap_err();
    assert_eq!(e.code, ErrorCode::StaleData);
    assert_eq!(e.message, MOVED);
    // Новое чтение с новым поколением снова проходит.
    assert!(check(&c, c.settings.generation()).is_ok());
}

#[test]
fn settle_turns_rejections_into_retries_only_when_moved() {
    let batch = || {
        vec![
            Verdict::Rejected("реестр фабрики не тот".into()),
            Verdict::Failed("узел".into()),
        ]
    };
    let kept = settle(batch(), false);
    assert!(matches!(&kept[0], Verdict::Rejected(w) if w == "реестр фабрики не тот"));
    let moved = settle(batch(), true);
    assert!(
        matches!(&moved[0], Verdict::Failed(w) if w.starts_with(MOVED) && w.ends_with("реестр фабрики не тот"))
    );
    assert!(matches!(&moved[1], Verdict::Failed(w) if w == "узел"));
}
