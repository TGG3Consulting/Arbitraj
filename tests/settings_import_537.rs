//! Файл: tests/settings_import_537.rs
//! Что делает: решение 537 — импорт настроек (api/settings_io_apply.rs apply, тот же код, что POST
//! /api/settings/import) ключей области «DEX» на настоящей SQLite, без моков. Id DEX — из записанных справочников
//! (pancakeswap-v3-bsc — GeckoTerminal tests/data/indexers_2026-10-24; aerodrome-slipstream — сети Base,
//! tests/data/base_settlement_public_sources.json):
//! (1) новая база: ключ живой базы BSC без «@» пишется «id@bsc» по dex.chain площадки записей без сети (bsc_dex) из
//!     того же файла (запись dex.chain — после ключа «DEX»: порядок не важен) или уже записанной в базе; ключ
//!     «id@base» — как есть; оба читаются площадками своих сетей (settings/dex_key.rs venue_suffix + owns);
//! (2) новая база, dex.chain площадки записей без сети нигде нет — ключ не записан, причина в отчёте; другие записи
//!     применяются;
//! (3) старая база (живая база BSC) — как раньше: ключ без «@» записан как есть; неизвестная область — прежняя причина.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::api::{settings_io, settings_io_apply, settings_io_fmt}, arb::settings, arb::storage.

use serde_json::json;
use tokio::sync::broadcast;

use arb::api::settings_io::Report;
use arb::api::settings_io_apply::apply;
use arb::api::settings_io_fmt::{self as fmt, Entry};
use arb::settings::dex_key::{owns, venue_suffix};
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;

const BSC_KEY: &str = "pancakeswap-v3-bsc";
const BASE_KEY: &str = "aerodrome-slipstream@base";

/// Хранилище на старой или новой базе (метка — как у main.rs при созданном файле). Паника — база не открылась.
async fn store(name: &str, new_base: bool) -> Store {
    let d = std::env::temp_dir().join(format!("arb-imp-537-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("arb.sqlite")).unwrap();
    if new_base {
        db.mark_new_base().unwrap();
    }
    let (tx, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let j = Journal::new(db.clone(), jtx);
    let s = Store::load(db, tx, j).await.unwrap();
    assert_eq!(s.legacy_base(), !new_base);
    s
}

/// Запись файла импорта через TOML (как экспорт). Принимает: имя, ключ области, значение.
fn entry(name: &str, scope: &str, v: &str) -> Entry {
    Entry {
        name: name.into(),
        scope: scope.into(),
        value: fmt::json_to_toml(&json!(v)).unwrap(),
    }
}

/// Файл живой базы: ключи «DEX» (без «@» и с «@base»), dex.chain площадок (по флагу), неизвестная область.
/// Проходит TOML туда и обратно, как настоящий файл. Принимает: класть ли dex.chain bsc_dex.
fn file(with_chain: bool) -> Vec<Entry> {
    let mut v = vec![
        entry("dex.kind", &format!("dex:{BSC_KEY}"), "pancakeswap_v3"),
        entry("dex.kind", &format!("dex:{BASE_KEY}"), "slipstream"),
        entry("dex.chain", "venue:base_dex", "base"),
        entry("dex.kind", "foo:bar", "uniswap_v2"),
    ];
    if with_chain {
        v.push(entry("dex.chain", "venue:bsc_dex", "bsc"));
    }
    let f = fmt::File {
        version: fmt::FORMAT_VERSION,
        new_base: false,
        setting: v,
        secrets: None,
    };
    let text = toml::to_string_pretty(&f).unwrap();
    toml::from_str::<fmt::File>(&text).unwrap().setting
}

/// Области применённых записей. Ошибок нет.
fn applied(r: &Report) -> Vec<String> {
    r.applied.iter().map(|a| a.scope.clone()).collect()
}

/// Ключ читается площадкой своей сети (две площадки DEX — как в процессе «BSC + Base»). Паника — нет.
fn read_by(s: &Store, venue: &str, key: &str) {
    let sfx = venue_suffix(s, venue, false).unwrap();
    assert!(owns(key, sfx.as_deref()), "{venue} {sfx:?} {key}");
    assert!(
        s.get_exact("dex.kind", &Scope::Dex(key.into())).is_some(),
        "{key}"
    );
}

#[tokio::test]
async fn new_base_keys_get_net() {
    // Id DEX — из записанных справочников, не придуманы.
    let gt = std::fs::read_to_string("tests/data/indexers_2026-10-24/arb_indexers_2026-10-24.json")
        .unwrap();
    let base = std::fs::read_to_string("tests/data/base_settlement_public_sources.json").unwrap();
    assert!(gt.contains(BSC_KEY) && base.contains(BASE_KEY.trim_end_matches("@base")));
    let s = store("new-file", true).await;
    let mut r = Report::default();
    apply(&s, file(true), false, &mut r).await.unwrap();
    let ok = applied(&r);
    assert!(ok.contains(&format!("dex:{BSC_KEY}@bsc")), "{ok:?}");
    assert!(ok.contains(&format!("dex:{BASE_KEY}")), "{ok:?}");
    assert_eq!(r.failed.len(), 1);
    assert_eq!(r.failed[0].reason, "неизвестная область «foo:bar»");
    assert!(
        s.get_exact("dex.kind", &Scope::Dex(BSC_KEY.into()))
            .is_none()
    );
    read_by(&s, "bsc_dex", &format!("{BSC_KEY}@bsc"));
    read_by(&s, "base_dex", BASE_KEY);
    assert!(!owns(&format!("{BSC_KEY}@bsc"), Some("@base")));
    // dex.chain уже записана в базе, в файле её нет — та же сеть.
    let t = store("new-stored", true).await;
    t.set(
        "dex.chain",
        Scope::Venue("bsc_dex".into()),
        Some(json!("bsc")),
        "тест",
    )
    .await
    .unwrap();
    let mut r = Report::default();
    apply(&t, file(false), false, &mut r).await.unwrap();
    assert!(applied(&r).contains(&format!("dex:{BSC_KEY}@bsc")));
    read_by(&t, "bsc_dex", &format!("{BSC_KEY}@bsc"));
}

#[tokio::test]
async fn new_base_no_net_refused() {
    let s = store("new-none", true).await;
    let mut r = Report::default();
    apply(&s, file(false), false, &mut r).await.unwrap();
    let refused: Vec<_> = r
        .failed
        .iter()
        .filter(|f| f.scope == format!("dex:{BSC_KEY}"))
        .collect();
    assert_eq!(refused.len(), 1, "{:?}", applied(&r));
    let why = &refused[0].reason;
    assert!(
        why.contains("решение 537") && why.contains("dex.chain") && why.contains("bsc_dex"),
        "{why}"
    );
    assert!(
        s.all()
            .iter()
            .all(|(_, sc, _)| !matches!(sc, Scope::Dex(k) if k.starts_with(BSC_KEY)))
    );
    assert!(applied(&r).contains(&format!("dex:{BASE_KEY}")));
}

#[tokio::test]
async fn legacy_base_unchanged() {
    let s = store("legacy", false).await;
    let mut r = Report::default();
    apply(&s, file(true), false, &mut r).await.unwrap();
    let ok = applied(&r);
    assert!(ok.contains(&format!("dex:{BSC_KEY}")), "{ok:?}");
    assert!(ok.contains(&format!("dex:{BASE_KEY}")), "{ok:?}");
    assert!(
        s.get_exact("dex.kind", &Scope::Dex(BSC_KEY.into()))
            .is_some()
    );
    assert!(
        s.get_exact("dex.kind", &Scope::Dex(format!("{BSC_KEY}@bsc")))
            .is_none()
    );
    assert_eq!(r.failed.len(), 1);
    assert_eq!(r.failed[0].reason, "неизвестная область «foo:bar»");
}
