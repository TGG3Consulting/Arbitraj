//! Файл: tests/wallet_address_622_base.rs
//! Что проверяет: решение 622 (К23) — столбец dex_wallets.address: прежняя сборка работает на базе с ним (откат), старая
//! база его получает, до первого пароля ответ прежний. Стенд — wallet_address_622_common.
//! Кто вызывает: cargo test.

mod wallet_address_622_common;

use arb::gateway::errors::ErrorCode;
use arb::venues::bsc_dex::wallet::read_address::read_address;
use wallet_address_622_common::{ADDR, dir, first, start};

/// Запросы прежней сборки (a6c3ddfc9: settings/accounts/db.rs load, edit_map.rs insert_locked) — дословно.
#[tokio::test]
async fn previous_build_works_on_the_new_column() {
    let d = dir("rollback");
    let id = first(&d).await;
    let c = rusqlite::Connection::open(d.join("t.sqlite")).unwrap();
    let old = "SELECT id, name, secret, executor, queue_key, created_at, executor_version, executor_wrapped \
               FROM dex_wallets";
    let ids = |c: &rusqlite::Connection| -> Vec<String> {
        let mut q = c.prepare(old).unwrap();
        q.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(ids(&c), std::slice::from_ref(&id));
    c.execute(
        "INSERT INTO dex_wallets (id, name, secret, executor, queue_key, created_at)
                 VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
        ["w9", "Старая сборка", "wallet.w9.key", "bsc_dex:w9", "2026-12-24T00:00:00Z"],
    )
    .unwrap();
    assert_eq!(ids(&c).len(), 2);
    drop(c);
    // И снова новая сборка: кошелёк, добавленный прежней, — без адреса.
    let (st, _) = start(&d).await;
    assert_eq!(st.settings.accounts().wallet("w9").unwrap().address, None);
    assert_eq!(st.settings.accounts().wallet(&id).unwrap().address.as_deref(), Some(ADDR));
}

#[tokio::test]
async fn old_base_gets_the_column() {
    let d = dir("old");
    // Таблица dex_wallets сборки a6c3ddfc9 (SCHEMA и ADDED_COLUMNS того коммита).
    let c = rusqlite::Connection::open(d.join("t.sqlite")).unwrap();
    c.execute_batch(
        "CREATE TABLE dex_wallets (id TEXT PRIMARY KEY, name TEXT NOT NULL, secret TEXT NOT NULL, executor TEXT, \
         queue_key TEXT NOT NULL, created_at TEXT NOT NULL, executor_version TEXT, executor_wrapped TEXT);
         INSERT INTO dex_wallets (id, name, secret, queue_key, created_at) \
         VALUES ('w1', 'Прежний', 'wallet.w1.key', 'bsc_dex:w1', '2026-12-01T00:00:00Z');",
    )
    .unwrap();
    drop(c);
    let (st, p) = start(&d).await;
    let w = st.settings.accounts().wallet("w1").unwrap();
    assert_eq!((w.name.as_str(), w.address), ("Прежний", None));
    // Адреса в записи нет — до пароля прежний отказ.
    st.settings.accounts().map_set("probe", Some("w1"), "тест").await.unwrap();
    assert_eq!(read_address(&p.ctx).unwrap_err().code, ErrorCode::SecretsLocked);
}
