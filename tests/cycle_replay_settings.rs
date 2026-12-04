//! Файл: tests/cycle_replay_settings.rs
//! Что проверяет: настройки на момент (src/replay/settings_at.rs) — изменение позже момента откатывается по
//! settings_history (значение до изменения), изменение раньше момента действует. База — схема бота (Db::open), копия
//! открывается только на чтение (src/replay/db.rs open_ro).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay::{db, settings_at}, settings (Store), storage (Db, Journal).

use arb::replay::settings_at;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use serde_json::json;
use tokio::sync::broadcast;

#[tokio::test]
async fn settings_revert_by_history() {
    let dirp = std::env::temp_dir().join(format!("arb_cycle_replay_hist_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dirp);
    std::fs::create_dir_all(&dirp).unwrap();
    let db = Db::open(&dirp.join("arb.sqlite")).unwrap();
    store(&db)
        .await
        .set("size.max_evals", Scope::Global, Some(json!(7)), "тест")
        .await
        .unwrap();
    db.call(|c| {
        c.execute(
            "UPDATE settings_history SET changed_at='2026-10-23T12:00:00+00:00', old_value='5'",
            [],
        )
    })
    .await
    .unwrap();
    drop(db);
    let arb = arb::replay::db::open_ro(&dirp.join("arb.sqlite"), "settings").unwrap();
    let now: Vec<(String, String, String)> = arb
        .prepare("SELECT name, scope, value FROM settings")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let hist = settings_at::history(&arb).unwrap();
    let mut sa = settings_at::SettingsAt::new(now, hist, dirp.join("tmp")).unwrap();
    let at = arb::settings::read::At::default();
    let before = sa
        .at("2026-10-23T11:00:00Z".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(before.integer("size.max_evals", at).unwrap(), 5);
    let after = sa
        .at("2026-10-23T13:00:00Z".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(after.integer("size.max_evals", at).unwrap(), 7);
    sa.close();
}

async fn store(db: &Db) -> Store {
    let (c, _) = broadcast::channel(16);
    let (j, _) = broadcast::channel(16);
    Store::load(db.clone(), c, Journal::new(db.clone(), j))
        .await
        .unwrap()
}
