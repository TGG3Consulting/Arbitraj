//! Файл: tests/process_nets_531.rs
//! Что делает: решение 531 (шаг 6 плана сетей) — состав процесса из настроек на настоящей SQLite: метка новой базы
//! (storage/base_mark.rs); процесс «только Base» (новая база, dex.venues = [base_dex]) — без bsc_dex, без общих адресов
//! узла BSC, без прежних веток BSC; «только BSC» — в старой базе как раньше (bsc_dex без dex.venues), в новой — из
//! dex.venues; «BSC + Base» — в старой и в новой базе. Тот же код, что у main.rs: dex_venues::compose.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::storage (Db, Journal), arb::settings (Store, evm_profiles), arb::gateway::registry,
//! arb::venues::bsc_dex (dex_venues, ctx). Моков нет: идентичность Base — профиль сетей (evm_profiles::PROFILES).

use arb::gateway::contract::VenueKind;
use arb::gateway::errors::ErrorCode;
use arb::gateway::registry::Registry;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::dex_venues;
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Папка базы теста (своя на имя и процесс).
fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("arb-nets-531-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Хранилище на новой (метка, как у main.rs при созданном файле) или старой базе. Возвращает: настройки и журнал.
async fn store(name: &str, new_base: bool) -> (Store, Journal, std::path::PathBuf) {
    let d = dir(name);
    let db = Db::open(&d.join("arb.sqlite")).unwrap();
    assert!(db.fresh(), "файл базы создан этим открытием");
    if new_base {
        db.mark_new_base().unwrap();
    }
    let (tx, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let s = Store::load(db, tx, journal.clone()).await.unwrap();
    assert_eq!(s.legacy_base(), !new_base);
    (s, journal, d)
}

/// Задаёт настройку; паника — запись не прошла.
async fn set(s: &Store, name: &str, scope: Scope, v: Value) {
    s.set(name, scope, Some(v), "тест").await.unwrap();
}

/// Идентичность Base по профилю сетей (evm_profiles: base, 8453, op_stack_eip1559).
async fn base_identity(s: &Store) {
    let p = arb::settings::evm_profiles::profile("base_dex").unwrap();
    let v = Scope::Venue("base_dex".into());
    set(s, "dex.chain", v.clone(), json!(p.chain)).await;
    set(s, "dex.evm_chain_id", v.clone(), json!(p.evm_chain_id)).await;
    set(s, "dex.gas_mode", v, json!(p.gas_mode)).await;
}

/// Состав процесса тем же кодом, что main.rs. Возвращает: id площадок DEX.
async fn compose(s: &Store, j: &Journal) -> Vec<&'static str> {
    dex_venues::compose(s, &Registry::new(), j).await.to_vec()
}

/// Окружение площадки DEX (как в тестовых помощниках адаптера), без узла.
fn ctx(s: &Store, j: &Journal, d: &std::path::Path, id: &'static str, all: &'static [&'static str]) -> Ctx {
    Ctx {
        raw: arb::storage::raw_log::RawLog::start(d.join("raw"), s.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place { id, all },
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings: s.clone(),
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal: j.clone(),
    }
}

/// Метка новой базы ставится один раз и остаётся при следующем открытии; старая база её не получает.
#[tokio::test]
async fn new_base_mark_survives_reopen_and_old_base_stays_old() {
    let d = dir("mark");
    let path = d.join("arb.sqlite");
    let db = Db::open(&path).unwrap();
    assert!(db.fresh() && !db.new_base());
    db.mark_new_base().unwrap();
    assert!(db.new_base());
    drop(db);
    let again = Db::open(&path).unwrap();
    assert!(!again.fresh() && again.new_base());
    let old = d.join("old.sqlite");
    drop(Db::open(&old).unwrap());
    let reopened = Db::open(&old).unwrap();
    assert!(!reopened.fresh() && !reopened.new_base());
}

/// Только Base: в составе нет bsc_dex, общие адреса узла BSC площадке Base не действуют, прежних веток BSC нет.
#[tokio::test]
async fn only_base_process_has_nothing_of_bsc() {
    let (s, j, d) = store("only-base", true).await;
    base_identity(&s).await;
    // Настройки BSC, оставшиеся в базе, процесс без bsc_dex не читает.
    set(&s, "bsc.node_http_url", Scope::Global, json!("https://bsc-rpc.publicnode.com")).await;
    set(&s, "dex.venues", Scope::Global, json!(["base_dex"])).await;
    let ids = compose(&s, &j).await;
    assert_eq!(ids, ["base_dex"]);
    assert!(s.resolve("bsc.node_http_url", Some("base_dex"), None).is_none());
    let c = ctx(&s, &j, &d, "base_dex", &["base_dex"]);
    assert!(!c.legacy_records());
    assert_eq!(c.net_label(), "base");
    let e = c.next_block().unwrap_err();
    assert_eq!(e.code, ErrorCode::NotConfigured, "{}", e.message);
    // Новая база: сеть по умолчанию — любая сеть площадки, не только bsc.
    s.venue_kinds()
        .set([("base_dex".to_string(), VenueKind::Dex)]);
    set(&s, "dex.default_chain", Scope::Global, json!("base")).await;
}

/// Только BSC: старая база без dex.venues — bsc_dex, как раньше (время блока — прежнее); новая — из dex.venues, у
/// bsc_dex новой базы прежних веток нет: интервал блока — настройкой.
#[tokio::test]
async fn only_bsc_old_as_before_new_from_settings() {
    let (old, j, d) = store("only-bsc-old", false).await;
    assert_eq!(compose(&old, &j).await, ["bsc_dex"]);
    let c = ctx(&old, &j, &d, "bsc_dex", Place::BSC.all);
    assert!(c.legacy_records());
    assert_eq!(c.net_label(), "BSC");
    let nb = c.next_block().unwrap();
    assert_eq!((nb.min_s, nb.max_s), (0, 1));

    let (new, j, d) = store("only-bsc-new", true).await;
    assert!(compose(&new, &j).await.is_empty(), "новая база без dex.venues — площадок DEX нет");
    set(&new, "dex.venues", Scope::Global, json!(["bsc_dex"])).await;
    assert_eq!(compose(&new, &j).await, ["bsc_dex"]);
    let c = ctx(&new, &j, &d, "bsc_dex", Place::BSC.all);
    assert!(!c.legacy_records());
    assert_eq!(c.next_block().unwrap_err().code, ErrorCode::NotConfigured);
    set(&new, "dex.block_interval_ms", Scope::Venue("bsc_dex".into()), json!(750)).await;
    let nb = c.next_block().unwrap();
    assert_eq!((nb.min_s, nb.max_s), (0, 1));
}

/// BSC + Base: старая база — bsc_dex первой и dex.venues сверх неё (bsc_dex в списке — повтор, сеть по умолчанию —
/// только bsc); новая — dex.venues целиком, без требования исторической BSC.
#[tokio::test]
async fn bsc_and_base_in_old_and_new_base() {
    let (old, j, _) = store("both-old", false).await;
    base_identity(&old).await;
    set(&old, "dex.venues", Scope::Global, json!(["bsc_dex", "base_dex"])).await;
    let (ids, reasons) = dex_venues::extra(&old);
    assert!(ids.is_empty(), "{ids:?}");
    assert!(reasons.iter().any(|r| r.contains("повтор площадки «bsc_dex»")), "{reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("для исторических записей")), "{reasons:?}");
    set(&old, "dex.default_chain", Scope::Global, json!("bsc")).await;
    set(&old, "dex.chain", Scope::Venue("bsc_dex".into()), json!("bsc")).await;
    assert_eq!(compose(&old, &j).await, ["bsc_dex", "base_dex"]);
    old.venue_kinds().set([
        ("bsc_dex".to_string(), VenueKind::Dex),
        ("base_dex".to_string(), VenueKind::Dex),
    ]);
    assert!(
        old.set("dex.default_chain", Scope::Global, Some(json!("base")), "тест")
            .await
            .is_err()
    );

    let (new, j, _) = store("both-new", true).await;
    base_identity(&new).await;
    set(&new, "dex.chain", Scope::Venue("bsc_dex".into()), json!("bsc")).await;
    set(&new, "dex.venues", Scope::Global, json!(["bsc_dex", "base_dex"])).await;
    assert_eq!(compose(&new, &j).await, ["bsc_dex", "base_dex"]);
    new.venue_kinds().set([
        ("bsc_dex".to_string(), VenueKind::Dex),
        ("base_dex".to_string(), VenueKind::Dex),
    ]);
    set(&new, "dex.default_chain", Scope::Global, json!("base")).await;
}
