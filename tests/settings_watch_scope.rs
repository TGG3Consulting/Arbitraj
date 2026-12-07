//! Файл: tests/settings_watch_scope.rs
//! Что делает: аудит нескольких сетей — подписка на изменения настроек площадки DEX отбирает изменения по области
//! (settings/live.rs Watch::scoped + settings/dex_key.rs place_filter — то же, что venues/bsc_dex/ctx_place.rs watch)
//! на настоящей SQLite (Store::load), без моков. Две площадки DEX: bsc_dex (сеть bsc по умолчанию) и base_dex (base):
//! (а) правка dex.* у bsc_dex (область «площадка») и у ключа DEX сети по умолчанию не будит наблюдателя base_dex;
//! (б) правка ключа DEX «id@base» будит base_dex и не будит bsc_dex;
//! (в) общая настройка (вся система) будит обоих.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::settings::{dex_key, live, scope, store}, arb::storage. Моков нет.

use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::settings::dex_key::place_filter;
use arb::settings::live::Watch;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;

/// Две площадки DEX в своей папке: bsc_dex — bsc (сеть по умолчанию), base_dex — base. Паника — SQLite или запись.
async fn two_nets() -> Store {
    let dir = std::env::temp_dir().join(format!("arb-watch-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (tx, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let s = Store::load(db.clone(), tx, Journal::new(db, jtx))
        .await
        .unwrap();
    for (n, sc, v) in [
        ("dex.chain", Scope::Venue("bsc_dex".into()), "bsc"),
        ("dex.chain", Scope::Venue("base_dex".into()), "base"),
        ("dex.default_chain", Scope::Global, "bsc"),
    ] {
        s.set(n, sc, Some(json!(v)), "тест").await.unwrap();
    }
    s
}

/// Подписка площадки DEX на dex.* с отбором по области (как ctx_place.rs watch). Ошибок нет.
fn watch(s: &Store, venue: &str) -> Watch {
    Watch::new(s.subscribe(), vec!["dex.".into()]).scoped(place_filter(
        s.clone(),
        venue.into(),
        false,
    ))
}

/// Запись настройки. Паника — запись не прошла.
async fn set(s: &Store, name: &str, scope: Scope, v: Value) {
    s.set(name, scope, Some(v), "тест").await.unwrap();
}

#[tokio::test]
async fn bsc_dex_edits_do_not_wake_base_dex() {
    let s = two_nets().await;
    let mut bsc = watch(&s, "bsc_dex");
    let mut base = watch(&s, "base_dex");

    // (а) Область «площадка» bsc_dex и ключ DEX сети по умолчанию (без «@»).
    set(
        &s,
        "dex.verify_retry_s",
        Scope::Venue("bsc_dex".into()),
        json!(5),
    )
    .await;
    set(
        &s,
        "dex.v2_fee_pct",
        Scope::Dex("pancakeswap_v2".into()),
        json!("0.25"),
    )
    .await;
    assert!(
        base.try_next().is_none(),
        "правка bsc_dex разбудила base_dex"
    );
    assert_eq!(
        bsc.try_next().map(|c| c.name),
        Some("dex.verify_retry_s".into())
    );
    assert_eq!(
        bsc.try_next().map(|c| c.name),
        Some("dex.v2_fee_pct".into())
    );
    assert!(bsc.try_next().is_none());

    // (б) Ключ DEX сети base — только base_dex.
    set(
        &s,
        "dex.v2_fee_pct",
        Scope::Dex("uniswap_v2@base".into()),
        json!("0.3"),
    )
    .await;
    assert!(
        bsc.try_next().is_none(),
        "правка ключа «@base» разбудила bsc_dex"
    );
    let c = base
        .try_next()
        .expect("base_dex не увидел правку своего ключа DEX");
    assert_eq!(c.scope, Scope::Dex("uniswap_v2@base".into()));

    // (в) Вся система — обоих.
    set(&s, "dex.id_max_len", Scope::Global, json!(64)).await;
    assert!(
        bsc.try_next().is_some(),
        "общая настройка не разбудила bsc_dex"
    );
    assert!(
        base.try_next().is_some(),
        "общая настройка не разбудила base_dex"
    );
}
