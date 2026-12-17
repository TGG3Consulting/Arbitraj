//! Файл: settings/accounts/edit_list_tests.rs
//! Что проверяет: решение 573 — список кошельков строки «DEX ↔ DEX» (F87, F89): привязка строки в базе учёта (как у
//! живой базы BSC до решения — одна строка dex_wallet_map) переносится в список из одного при загрузке; list_set
//! пишет список, привязка = первый кошелёк (row_at и старый бинарь видят один кошелёк), список переживает перезапуск;
//! смена привязки прежним путём (map_set) — действует привязка; повтор кошелька и чужая строка — отказ.
//! Кто вызывает: cargo test.
//! От чего зависит: settings/accounts/{edit_list, db, edit_map}.rs, storage/db.rs.

use chrono::Utc;
use tokio::sync::broadcast;

use crate::storage::db::Db;
use crate::storage::journal::Journal;

use super::super::Accounts;

async fn open(db: &Db) -> Accounts {
    let (tx, _) = broadcast::channel(8);
    Accounts::load(db.clone(), Journal::new(db.clone(), tx)).await.unwrap()
}

#[tokio::test]
async fn dex_dex_list_migrates_and_keeps_first_bound() {
    let d = std::env::temp_dir().join(format!(
        "arb-list-573-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    db.call(|c| {
        for (id, name) in [("w1", "Циклы 1"), ("w2", "Циклы 2")] {
            c.execute(
                "INSERT INTO dex_wallets (id, name, secret, executor, queue_key, created_at) VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
                rusqlite::params![id, name, format!("wallet.{id}.key"), format!("bsc_dex#{id}"), "2026-12-17T00:00:00Z"],
            )?;
        }
        c.execute(
            "INSERT INTO dex_wallet_map (row, wallet, updated_at) VALUES ('dex_dex@bsc_dex', 'w1', '2026-12-17T00:00:00Z')",
            [],
        )
        .map(|_| ())
    })
    .await
    .unwrap();
    let a = open(&db).await;
    assert_eq!(a.list_of("dex_dex@bsc_dex"), vec!["w1".to_string()], "привязка → список из одного");
    let two = vec!["w2".to_string(), "w1".to_string()];
    assert!(a.list_set("dex_dex@bsc_dex", two.clone(), "тест").await.unwrap());
    assert!(!a.list_set("dex_dex@bsc_dex", two.clone(), "тест").await.unwrap(), "тот же список — без изменений");
    assert_eq!(a.row("dex_dex@bsc_dex").as_deref(), Some("w2"), "привязка = первый кошелёк");
    let dup = vec!["w1".to_string(), "w1".to_string()];
    assert!(a.list_set("dex_dex@bsc_dex", dup, "тест").await.is_err());
    assert!(a.list_set("probe@bsc_dex", two.clone(), "тест").await.is_err(), "список — только у DEX ↔ DEX");
    let b = open(&db).await;
    assert_eq!(b.list_of("dex_dex@bsc_dex"), two, "список переживает перезапуск");
    b.map_set("dex_dex@bsc_dex", Some("w1"), "тест").await.unwrap();
    assert_eq!(b.list_of("dex_dex@bsc_dex"), vec!["w1".to_string()], "привязку сменили прежним путём — действует она");
    assert!(b.list_set("dex_dex@bsc_dex", Vec::new(), "тест").await.unwrap());
    assert!(b.list_of("dex_dex@bsc_dex").is_empty() && b.row("dex_dex@bsc_dex").is_none(), "пустой список — строки нет");
}
