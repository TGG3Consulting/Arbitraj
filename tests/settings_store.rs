//! Файл: tests/settings_store.rs
//! Что делает: проверяет хранилище настроек на настоящей базе SQLite во временной папке:
//! проверку значений, подстановку области, историю, рассылку изменений, очистку.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::settings, arb::storage. Моков нет — настоящая база.

use arb::settings::read::At;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use serde_json::json;
use tokio::sync::broadcast;

/// Новая база во временной папке. Возвращает хранилище и приёмник изменений.
async fn fresh(name: &str) -> (Store, broadcast::Receiver<arb::settings::live::Change>) {
    let dir = std::env::temp_dir().join(format!("arb-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (tx, rx) = broadcast::channel(16);
    let (jtx, _) = broadcast::channel(16);
    let journal = arb::storage::journal::Journal::new(db.clone(), jtx);
    (Store::load(db, tx, journal).await.unwrap(), rx)
}

#[tokio::test]
async fn not_set_means_not_configured() {
    let (s, _) = fresh("notset").await;
    let err = s
        .decimal("money.min_profit_usd", At::default())
        .unwrap_err();
    assert_eq!(err.code, arb::gateway::errors::ErrorCode::NotConfigured);
}

#[tokio::test]
async fn set_resolve_history_and_live() {
    let (s, mut rx) = fresh("live").await;
    s.set(
        "feed.stale_after_ms",
        Scope::Venue("bingx".into()),
        Some(json!(1500)),
        "тест",
    )
    .await
    .unwrap();
    let ch = rx.recv().await.unwrap();
    assert_eq!(ch.name, "feed.stale_after_ms");
    assert_eq!(
        s.integer(
            "feed.stale_after_ms",
            At {
                venue: Some("bingx"),
                coin: None
            }
        )
        .unwrap(),
        1500
    );
    // Для другой площадки значения нет: подстановки из другой площадки не бывает.
    assert!(
        s.integer(
            "feed.stale_after_ms",
            At {
                venue: Some("other"),
                coin: None
            }
        )
        .is_err()
    );
    let h = s
        .history(Some("feed.stale_after_ms".into()), 10)
        .await
        .unwrap();
    assert_eq!(h.len(), 1);
}

#[tokio::test]
async fn coin_beats_venue_beats_global() {
    let (s, _) = fresh("scope").await;
    s.set(
        "money.max_per_trade_usd",
        Scope::Global,
        Some(json!("100")),
        "тест",
    )
    .await
    .unwrap();
    s.set(
        "money.max_per_trade_usd",
        Scope::Venue("bingx".into()),
        Some(json!("50.5")),
        "тест",
    )
    .await
    .unwrap();
    let g = s.decimal("money.max_per_trade_usd", At::default()).unwrap();
    let v = s
        .decimal(
            "money.max_per_trade_usd",
            At {
                venue: Some("bingx"),
                coin: None,
            },
        )
        .unwrap();
    assert_eq!(g.to_string(), "100");
    assert_eq!(v.to_string(), "50.5");
}

#[tokio::test]
async fn rejects_bad_values_and_scopes() {
    let (s, _) = fresh("bad").await;
    assert!(
        s.set(
            "profit.liquidity_share_h",
            Scope::Venue("x".into()),
            Some(json!("1.5")),
            "т"
        )
        .await
        .is_err()
    );
    assert!(
        s.set(
            "profit.liquidity_share_h",
            Scope::Global,
            Some(json!("0.5")),
            "т"
        )
        .await
        .is_err()
    );
    assert!(
        s.set(
            "bsc.node_ws_url",
            Scope::Global,
            Some(json!("ftp://x")),
            "т"
        )
        .await
        .is_err()
    );
    assert!(
        s.set("no.such.setting", Scope::Global, Some(json!(1)), "т")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn clear_removes_value() {
    let (s, _) = fresh("clear").await;
    s.set(
        "ledger.reconcile_interval_s",
        Scope::Global,
        Some(json!(60)),
        "т",
    )
    .await
    .unwrap();
    s.set("ledger.reconcile_interval_s", Scope::Global, None, "т")
        .await
        .unwrap();
    assert!(
        s.integer("ledger.reconcile_interval_s", At::default())
            .is_err()
    );
}

#[tokio::test]
async fn same_value_writes_nothing() {
    let (s, _) = fresh("same").await;
    assert!(
        s.set("signal.min_hold_ms", Scope::Global, Some(json!(5)), "т")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        s.set("signal.min_hold_ms", Scope::Global, Some(json!(5)), "т")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        s.history(Some("signal.min_hold_ms".into()), 10)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn concurrent_writes_keep_cache_equal_to_db() {
    let (s, _) = fresh("race").await;
    let mut tasks = Vec::new();
    for i in 1..=20u64 {
        let s = s.clone();
        tasks.push(tokio::spawn(async move {
            s.set(
                "signal.min_hold_updates",
                Scope::Global,
                Some(json!(i)),
                "т",
            )
            .await
            .unwrap();
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    // Последняя запись в истории должна совпадать со значением в памяти.
    let last = s
        .history(Some("signal.min_hold_updates".into()), 1)
        .await
        .unwrap();
    let cached = s.integer("signal.min_hold_updates", At::default()).unwrap();
    assert_eq!(last[0]["new"], json!(cached));
}

#[tokio::test]
async fn stale_list_append_cannot_replace_another_wallets_entry() {
    let (store, _) = fresh("concurrent-operator-change").await;
    let scope = Scope::Venue("eth_dex".into());
    let name = "native_rfq.roles";
    let original = json!(["network 1 ethereum"]);
    store
        .set(name, scope.clone(), Some(original.clone()), "seed")
        .await
        .unwrap();
    let a = json!(["network 1 ethereum", "module A"]);
    let b = json!(["network 1 ethereum", "module B"]);
    let (first, second) = tokio::join!(
        store.set_checked(
            name,
            scope.clone(),
            Some(a.clone()),
            "a",
            Some(Some(original.clone()))
        ),
        store.set_checked(
            name,
            scope.clone(),
            Some(b.clone()),
            "b",
            Some(Some(original.clone()))
        )
    );
    assert_ne!(first.is_ok(), second.is_ok());
    assert_eq!(
        store.get_exact(name, &scope),
        Some(if first.is_ok() { a } else { b })
    );
    assert!(
        store
            .set_checked(name, scope.clone(), None, "stale", Some(Some(original)))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn channel_tip_matrix_is_atomic_and_persists_independently_of_legacy_and_other_channels() {
    let name = "channel.tip_matrix";
    let enabled = "channel.tip_matrix_enabled";
    let a = Scope::Channel("club48".into());
    let b = Scope::Channel("jetbuilder".into());
    let (s, _) = fresh("tip-matrix").await;
    for (key, value) in [
        ("channel.tip_enabled", json!(true)),
        ("channel.tip_bnb", json!("0.001")),
    ] {
        s.set(key, a.clone(), Some(value), "test").await.unwrap();
    }
    assert!(s.get_exact(name, &a).is_none());
    assert!(s.get_exact(enabled, &a).is_none());
    let matrix = json!([{"from":"0","to":"10","pct":"1"},{"from":"10","to":null,"pct":"2"}]);
    s.set(name, a.clone(), Some(matrix.clone()), "test")
        .await
        .unwrap();
    for flag in [true, false] {
        s.set(enabled, a.clone(), Some(json!(flag)), "test")
            .await
            .unwrap();
    }
    assert!(
        s.set(
            name,
            a.clone(),
            Some(json!([{"from":"0","to":"10","pct":"1"},{"from":"9","to":null,"pct":"2"}])),
            "test"
        )
        .await
        .is_err()
    );
    assert!(
        s.set(name, Scope::Global, Some(json!([])), "test")
            .await
            .is_err()
    );
    drop(s);
    let dir = std::env::temp_dir().join(format!("arb-test-tip-matrix-{}", std::process::id()));
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (tx, _) = broadcast::channel(16);
    let (jtx, _) = broadcast::channel(16);
    let journal = arb::storage::journal::Journal::new(db.clone(), jtx);
    let s = Store::load(db, tx, journal).await.unwrap();
    assert_eq!(s.get_exact(name, &a), Some(matrix));
    assert_eq!(s.get_exact(enabled, &a), Some(json!(false)));
    assert!(s.get_exact(name, &b).is_none());
    assert_eq!(s.get_exact("channel.tip_bnb", &a), Some(json!("0.001")));
    assert_eq!(s.get_exact("channel.tip_enabled", &a), Some(json!(true)));
}
