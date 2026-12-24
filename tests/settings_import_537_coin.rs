//! Файл: tests/settings_import_537_coin.rs
//! Что делает: решение 537 — импорт настроек области «монета» (api/settings_io_apply.rs apply, код POST
//! /api/settings/import) на настоящей SQLite, без моков; CAKE BSC 0x0e09…ce82 (справочник tests/data/indexers_2026-10-24).
//! (1) новая база: «coin:0x…» настроек, которые ядро читает по core/coin_key.rs scope_id, → «coin:0x…@bsc» (dex.chain
//!     bsc_dex из файла), читаются ядром (blacklist manual, Store::resolve); venue.ignore_deprecated_qty — как есть,
//!     читает адаптер BingX (symbols_qty.rs ignored, адрес без сети); (2) без dex.chain bsc_dex — адресные ключи
//!     отклонены с причиной, «coin:CAKE» как есть — блок по тикеру действует; (3) старая база — как раньше;
//!     (4) сторож набора настроек «монеты» (новая требует решения в COIN_PLAIN).
//! Кто вызывает: cargo test. От чего зависит: arb::api::settings_io*, arb::core::{blacklist, coin_key}, arb::settings,
//! arb::storage, arb::venues::bingx::symbols_qty.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::api::settings_io::Report;
use arb::api::settings_io_apply::{COIN_PLAIN, apply};
use arb::api::settings_io_fmt::{self as fmt, Entry};
use arb::core::types::{Asset, ChainId};
use arb::core::{blacklist, coin_key};
use arb::settings::catalog;
use arb::settings::schema::ScopeKind;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::venues::bingx::symbols_qty;

const CAKE: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";
/// Настройки, которые ядро читает по coin_key::scope_id (в файле теста).
const MOVED: &str = "coin.blocked coin.blocked_note profit.price_move_k transfer.max_time_s";
/// Настройки каталога с областью «монета» на 24.12.2026 (сторож coin_scope_settings_known); coin.late_buy (решение 627) пишет
/// адаптер и читают ядро и адаптер — все по coin_key::scope_id.
const KNOWN: &str = "coin.blocked coin.blocked_note coin.exit_tax_seen_pct coin.entry_blocked_venues \
    coin.entry_blocked_note profit.price_move_k transfer.max_time_s transfer.credit_amount_tolerance_pct \
    transfer.credit_mismatch_s venue.ignore_deprecated_qty coin.late_buy";

/// Хранилище на старой или новой базе (метка — как у main.rs). Паника — база не открылась.
async fn store(name: &str, new_base: bool) -> Store {
    let d = std::env::temp_dir().join(format!("arb-imp-537c-{name}-{}", std::process::id()));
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

/// Файл живой базы: настройки CAKE по адресу и по тикеру; dex.chain bsc_dex — по флагу. Через TOML туда и обратно.
fn file(with_chain: bool) -> Vec<Entry> {
    let c = format!("coin:{CAKE}");
    let mut rows: Vec<(&str, String, Value)> = vec![
        ("coin.blocked", c.clone(), json!(true)),
        ("coin.blocked_note", c.clone(), json!("ручной блок")),
        ("profit.price_move_k", c.clone(), json!("1.5")),
        ("transfer.max_time_s", c.clone(), json!(900)),
        ("venue.ignore_deprecated_qty", c, json!(true)),
        ("coin.blocked", "coin:CAKE".into(), json!(true)),
    ];
    if with_chain {
        rows.push(("dex.chain", "venue:bsc_dex".into(), json!("bsc")));
    }
    let setting = rows
        .into_iter()
        .map(|(n, sc, v)| Entry {
            name: n.into(),
            scope: sc,
            value: fmt::json_to_toml(&v).unwrap(),
        })
        .collect();
    let f = fmt::File {
        version: fmt::FORMAT_VERSION,
        new_base: false,
        setting,
        secrets: None,
    };
    let text = toml::to_string_pretty(&f).unwrap();
    toml::from_str::<fmt::File>(&text).unwrap().setting
}

/// Монета CAKE в сети `chain` (None — монета без сети, старая база). Ошибок нет.
fn cake(chain: Option<&str>) -> Asset {
    Asset {
        ticker: "CAKE".into(),
        chain: chain.map(|c| ChainId(c.into())),
        contract: Some(CAKE.parse().unwrap()),
    }
}

/// Пара (имя, область). Ошибок нет.
fn pair(n: &str, sc: &str) -> (String, String) {
    (n.to_string(), sc.to_string())
}

/// (имя, область) применённых записей. Ошибок нет.
fn applied(r: &Report) -> BTreeSet<(String, String)> {
    r.applied
        .iter()
        .map(|a| (a.name.clone(), a.scope.clone()))
        .collect()
}

#[tokio::test]
async fn new_base_coin_keys_read_by_core() {
    let gt = std::fs::read_to_string("tests/data/indexers_2026-10-24/arb_indexers_2026-10-24.json")
        .unwrap();
    assert!(gt.to_lowercase().contains(CAKE));
    let s = store("new", true).await;
    let mut r = Report::default();
    apply(&s, file(true), false, &mut r).await.unwrap();
    assert!(r.failed.is_empty());
    let ok = applied(&r);
    let net = format!("coin:{CAKE}@bsc");
    for n in MOVED.split_whitespace() {
        assert!(ok.contains(&pair(n, &net)), "{n}: {ok:?}");
    }
    assert!(ok.contains(&pair(
        "venue.ignore_deprecated_qty",
        &format!("coin:{CAKE}")
    )));
    assert!(ok.contains(&pair("coin.blocked", "coin:CAKE")));
    // Ядро: id монеты сети bsc — «0x…@bsc»; чёрный список, коэффициент и срок перевода читаются.
    let a = cake(Some("bsc"));
    let id = coin_key::scope_id(&a);
    assert_eq!(format!("coin:{id}"), net);
    assert_eq!(
        blacklist::manual(&s, &a, &[]),
        Some(Some("ручной блок".into()))
    );
    for n in ["profit.price_move_k", "transfer.max_time_s"] {
        let exact = s.get_exact(n, &arb::settings::scope::Scope::Coin(id.clone()));
        assert!(
            exact.is_some() && s.resolve(n, Some("bingx"), Some(&id)) == exact,
            "{n}"
        );
    }
    // Адаптер BingX — адрес без сети.
    assert!(symbols_qty::ignored(&s, &a));
}

#[tokio::test]
async fn new_base_coin_no_net_refused() {
    let s = store("new-none", true).await;
    let mut r = Report::default();
    apply(&s, file(false), false, &mut r).await.unwrap();
    let refused: BTreeSet<String> = r.failed.iter().map(|f| f.name.clone()).collect();
    let want: BTreeSet<String> = MOVED.split_whitespace().map(String::from).collect();
    assert_eq!(refused, want);
    assert!(
        r.failed
            .iter()
            .all(|f| f.reason.contains("решение 537") && f.reason.contains("bsc_dex"))
    );
    let ok = applied(&r);
    assert!(ok.contains(&pair(
        "venue.ignore_deprecated_qty",
        &format!("coin:{CAKE}")
    )));
    assert!(ok.contains(&pair("coin.blocked", "coin:CAKE")));
    // Блок по тикеру действует и в новой базе (запасное чтение, core/blacklist.rs manual).
    assert_eq!(blacklist::manual(&s, &cake(Some("bsc")), &[]), Some(None));
}

#[tokio::test]
async fn legacy_base_coin_unchanged() {
    let s = store("legacy", false).await;
    let mut r = Report::default();
    apply(&s, file(true), false, &mut r).await.unwrap();
    assert!(r.failed.is_empty());
    let ok = applied(&r);
    assert!(ok.iter().all(|(_, sc)| !sc.contains('@')), "{ok:?}");
    let a = cake(None);
    assert_eq!(coin_key::scope_id(&a), CAKE);
    assert_eq!(
        blacklist::manual(&s, &a, &[]),
        Some(Some("ручной блок".into()))
    );
    assert!(symbols_qty::ignored(&s, &a));
}

#[test]
fn coin_scope_settings_known() {
    let coin: BTreeSet<&str> = catalog::all()
        .filter(|d| d.scopes.contains(&ScopeKind::Coin))
        .map(|d| d.name)
        .collect();
    let known: BTreeSet<&str> = KNOWN.split_whitespace().collect();
    assert_eq!(
        coin, known,
        "новая настройка области «монета»: реши, как её ключ читается в новой базе (по coin_key::scope_id — с «@сеть», \
         или адаптером без сети — в COIN_PLAIN api/settings_io_apply.rs), и дополни этот список"
    );
    assert!(COIN_PLAIN.iter().all(|n| coin.contains(n)));
}
