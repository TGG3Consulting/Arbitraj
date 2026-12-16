//! Файл: tests/settings_import_537_venues.rs
//! Что делает: решение 537 (решение техлида 15.12) на настоящей SQLite, без моков:
//! (1) метка базы в файле экспорта (api/settings_io_fmt.rs File.new_base): новая база — «new_base = true», старая — без
//!     строки (файл прежний); файл без строки — старая база;
//! (2) dex.venues файла старой базы в новой базе (api/settings_io_apply.rs apply): bsc_dex — в начало списка, строка
//!     «dex.venues: добавлена bsc_dex (файл старой базы)» в отчёте; состав процесса (dex_venues::extra) — с bsc_dex;
//!     bsc_dex уже в списке, файл новой базы, старая база — значение как есть, строки нет; записи dex.venues в файле
//!     старой базы нет — в новой базе создаётся ["bsc_dex"], заданная не перетирается (bsc_dex в начало);
//! (3) core/coin_scope_migrate.rs old_ids: в новой базе id с сетью («0x…@bsc») — не старые тикеры (нет шума
//!     «неизвестные»), тикер — как раньше; старая база — как раньше (id с сетью берётся).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::api::{settings_io, settings_io_apply, settings_io_fmt}, arb::core::coin_scope_migrate,
//! arb::settings, arb::storage, arb::venues::bsc_dex::dex_venues.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::api::settings_io::Report;
use arb::api::settings_io_apply::apply;
use arb::api::settings_io_fmt::{self as fmt, Entry};
use arb::core::coin_scope_migrate::old_ids;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::venues::bsc_dex::dex_venues;

const CAKE: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";
const NOTE: &str = "dex.venues: добавлена bsc_dex (файл старой базы)";

/// Хранилище на старой или новой базе (метка — как у main.rs). Паника — база не открылась.
async fn store(name: &str, new_base: bool) -> Store {
    let d = std::env::temp_dir().join(format!("arb-imp-537v-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("arb.sqlite")).unwrap();
    if new_base {
        db.mark_new_base().unwrap();
    }
    let (tx, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let s = Store::load(db.clone(), tx, Journal::new(db, jtx))
        .await
        .unwrap();
    assert_eq!(s.legacy_base(), !new_base);
    s
}

/// Файл с одной записью dex.venues и меткой базы — через TOML туда и обратно. Возвращает: текст и записи.
fn file(list: Value, new_base: bool) -> (String, fmt::File) {
    let f = fmt::File {
        version: fmt::FORMAT_VERSION,
        new_base,
        setting: vec![Entry {
            name: "dex.venues".into(),
            scope: "global".into(),
            value: fmt::json_to_toml(&list).unwrap(),
        }],
        secrets: None,
    };
    let text = toml::to_string_pretty(&f).unwrap();
    let back = toml::from_str::<fmt::File>(&text).unwrap();
    (text, back)
}

/// Импорт файла в хранилище. Возвращает: отчёт и записанный dex.venues. Паника — сбой базы.
async fn import(s: &Store, f: fmt::File) -> (Report, Option<Value>) {
    let mut r = Report::default();
    apply(s, f.setting, f.new_base, &mut r).await.unwrap();
    assert!(r.failed.is_empty());
    (r, s.get_exact("dex.venues", &Scope::Global))
}

#[test]
fn export_marks_new_base() {
    let (new_text, new_file) = file(json!(["base_dex"]), true);
    assert!(new_text.contains("new_base = true") && new_file.new_base);
    let (old_text, old_file) = file(json!(["base_dex"]), false);
    assert!(!old_text.contains("new_base") && !old_file.new_base);
}

#[tokio::test]
async fn old_file_venues_get_bsc_dex_in_new_base() {
    let s = store("new-old", true).await;
    let (r, v) = import(&s, file(json!(["base_dex"]), false).1).await;
    assert_eq!(v, Some(json!(["bsc_dex", "base_dex"])));
    assert_eq!(r.notes, vec![NOTE.to_string()]);
    assert_eq!(
        dex_venues::extra(&s).0.first().map(String::as_str),
        Some("bsc_dex")
    );
    // Уже есть bsc_dex — как есть, строки нет.
    let s = store("new-has", true).await;
    let (r, v) = import(&s, file(json!(["base_dex", "bsc_dex"]), false).1).await;
    assert_eq!(v, Some(json!(["base_dex", "bsc_dex"])));
    assert!(r.notes.is_empty());
}

#[tokio::test]
async fn old_file_without_venues_creates_or_adds_bsc_dex() {
    // Файл старой базы без записи dex.venues (только dex.chain bsc_dex): там это «только bsc_dex».
    let no_list = || {
        let mut f = file(json!([]), false).1;
        f.setting = vec![Entry {
            name: "dex.chain".into(),
            scope: "venue:bsc_dex".into(),
            value: fmt::json_to_toml(&json!("bsc")).unwrap(),
        }];
        f
    };
    let created = "dex.venues: создана со значением [\"bsc_dex\"] (файл старой базы)".to_string();
    for (name, before, after, note) in [
        ("abs-none", None, json!(["bsc_dex"]), Some(created)),
        (
            "abs-base",
            Some(json!(["base_dex"])),
            json!(["bsc_dex", "base_dex"]),
            Some(NOTE.to_string()),
        ),
        (
            "abs-has",
            Some(json!(["bsc_dex"])),
            json!(["bsc_dex"]),
            None,
        ),
    ] {
        let s = store(name, true).await;
        if let Some(v) = before {
            s.set("dex.venues", Scope::Global, Some(v), "тест")
                .await
                .unwrap();
        }
        let (r, v) = import(&s, no_list()).await;
        assert_eq!(v, Some(after), "{name}");
        assert_eq!(r.notes, note.into_iter().collect::<Vec<_>>(), "{name}");
    }
    // Старая база и файл новой базы — записи не создаётся.
    for (name, new_base, from_new) in [("abs-legacy", false, false), ("abs-newfile", true, true)] {
        let s = store(name, new_base).await;
        let mut f = no_list();
        f.new_base = from_new;
        let (r, v) = import(&s, f).await;
        assert!(v.is_none() && r.notes.is_empty(), "{name}");
    }
}

#[tokio::test]
async fn new_file_and_legacy_base_unchanged() {
    let s = store("new-new", true).await;
    let (r, v) = import(&s, file(json!(["base_dex"]), true).1).await;
    assert_eq!(v, Some(json!(["base_dex"])));
    assert!(r.notes.is_empty());
    let s = store("legacy", false).await;
    let (r, v) = import(&s, file(json!(["base_dex"]), false).1).await;
    assert_eq!(v, Some(json!(["base_dex"])));
    assert!(r.notes.is_empty());
}

#[tokio::test]
async fn migrate_skips_net_ids_only_in_new_base() {
    let net_id = format!("{CAKE}@bsc");
    for (name, new_base) in [("mig-new", true), ("mig-old", false)] {
        let s = store(name, new_base).await;
        for id in [net_id.as_str(), "CAKE"] {
            s.set(
                "coin.blocked",
                Scope::Coin(id.into()),
                Some(json!(true)),
                "тест",
            )
            .await
            .unwrap();
        }
        let want: BTreeSet<String> = if new_base {
            ["CAKE".to_string()].into()
        } else {
            ["CAKE".to_string(), net_id.clone()].into()
        };
        assert_eq!(old_ids(&s), want, "{name}");
    }
}
