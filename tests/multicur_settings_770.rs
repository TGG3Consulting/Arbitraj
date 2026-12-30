//! Файл: tests/multicur_settings_770.rs
//! Что делает: решение 770, П1.1 — настройки валют биржи на настоящей SQLite: список у каждой биржи свой, без списка всё как раньше;
//! первая запись списка замораживает venue.quote_asset; коэффициент — галочка (выключена), число человека, период 3 часа; импорт
//! файлов прежних сборок и экспорт. Файл импорта проходит через TOML, как у кнопки.
//! Кто вызывает: cargo test. От чего зависит: arb::settings, arb::api::{settings, settings_io, settings_io_apply, settings_io_fmt},
//! arb::gateway::network_hint, tests/multicur_twin_common (биржа-подмена: составленные имена сетей). Настройки: ставит тест.

mod deod_661_common;
mod multicur_twin_common;

use arb::api::settings_io::Report;
use arb::api::settings_io_apply::apply;
use arb::api::settings_io_fmt::{self as fmt, Entry};
use arb::core::rebuild::retry_on;
use arb::core::types::{Cash, VenueId};
use arb::gateway::contract::VenueKind;
use arb::gateway::network_hint;
use arb::settings::catalog;
use arb::settings::read::At;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::settings::venue_quotes::{self as vq, FIXED, K, K_MANUAL, K_REFRESH, KEY, LIST};
use arb::storage::{db::Db, journal::Journal};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use multicur_twin_common::{ID, Twin};

async fn open(dir: &std::path::Path) -> Store {
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let ((tx, _), (jtx, _)) = (broadcast::channel(64), broadcast::channel(64));
    Store::load(db.clone(), tx, Journal::new(db, jtx)).await.unwrap()
}

fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("arb-770-set-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn store(name: &str) -> Store {
    open(&folder(name)).await
}

fn venue(v: &str) -> Scope {
    Scope::Venue(v.into())
}

fn at(v: &str) -> At<'_> {
    At { venue: Some(v), coin: None }
}

/// Запись настройки биржи; отказ — текстом.
async fn put(s: &Store, v: &str, name: &str, x: Value) -> Result<(), String> {
    let x = Some(x).filter(|x| !x.is_null());
    s.set(name, venue(v), x, "тест").await.map(|_| ()).map_err(|e| e.to_string())
}

fn list(s: &Store, v: &str) -> Vec<String> {
    vq::list(s, at(v)).unwrap()
}

/// Импорт записей (имя, биржа, значение) через текст файла.
async fn import(s: &Store, rows: &[(&str, &str, Value)]) -> Report {
    let entry = |(name, v, x): &(&str, &str, Value)| Entry {
        name: name.to_string(),
        scope: venue(v).to_key(),
        value: fmt::json_to_toml(x).unwrap(),
    };
    let f = fmt::File { version: fmt::FORMAT_VERSION, new_base: false, setting: rows.iter().map(entry).collect(), secrets: None };
    let back: fmt::File = toml::from_str(&toml::to_string_pretty(&f).unwrap()).unwrap();
    let mut r = Report::default();
    apply(s, back.setting, back.new_base, &mut r).await.unwrap();
    r
}

fn reasons(r: &Report) -> Vec<&str> {
    r.failed.iter().map(|f| f.reason.as_str()).collect()
}

/// База прежней сборки: действует venue.quote_asset, запуск и чтение ничего не пишут, менять её можно.
#[tokio::test]
async fn no_list_is_single_currency() {
    let d = folder("single");
    put(&open(&d).await, "mexc", KEY, json!("USDC")).await.unwrap();
    let s = open(&d).await;
    let before = s.all();
    assert_eq!(list(&s, "mexc"), ["USDC"]);
    assert_eq!(vq::tag(&s, at("mexc"), "USDC").unwrap(), Cash::Base);
    assert!(vq::tag(&s, at("mexc"), "USDT").unwrap_err().contains("USDT — не основная валюта биржи (USDC)"));
    assert!(!vq::is_set(&s, "mexc") && !vq::manual(&s, "mexc") && vq::k_of(&s, "mexc", "USDC").is_none());
    assert_eq!(s.all(), before);
    put(&s, "mexc", KEY, json!("USDT")).await.unwrap();
    assert_eq!(list(&s, "mexc"), ["USDT"]);
    // Не задана ничем — та же ошибка, что раньше.
    assert!(vq::list(&s, at("okx")).unwrap_err().message.contains(KEY));
}

/// С1: у каждой биржи список свой.
#[tokio::test]
async fn three_exchanges_have_own_lists() {
    let s = store("own").await;
    for (v, x) in [("mexc", json!(["USDC", "USDT"])), ("bingx", json!(["USDT"])), ("kucoin", json!(["USDT", "USDC", "FDUSD"]))] {
        put(&s, v, LIST, x).await.unwrap();
    }
    assert_eq!((list(&s, "mexc").len(), list(&s, "bingx").len(), list(&s, "kucoin").len()), (2, 1, 3));
    // Основной валюты не было — ею стала первая из списка.
    let base = |v: &str| vq::own(&s, &VenueId(v.into())).unwrap();
    assert_eq!((base("mexc").as_str(), base("bingx").as_str()), ("USDC", "USDT"));
    assert_eq!(vq::tag(&s, at("mexc"), "USDT").unwrap(), Cash::Named("USDT".into()));
    assert_eq!(vq::tag(&s, at("kucoin"), "USDT").unwrap(), Cash::Base);
}

/// К4: валюта, которой в коде нет.
#[tokio::test]
async fn third_currency_without_code() {
    let s = store("third").await;
    put(&s, "mexc", LIST, json!(["USDT", "ZUSD"])).await.unwrap();
    let cash = vq::tag(&s, at("mexc"), "ZUSD").unwrap();
    assert_eq!((&cash, vq::name(&s, at("mexc"), &cash).unwrap().as_str()), (&Cash::Named("ZUSD".into()), "ZUSD"));
    put(&s, "mexc", K, json!(["ZUSD 1.0020"])).await.unwrap();
    assert_eq!(vq::k_of(&s, "mexc", "ZUSD").unwrap().to_string(), "1.002");
}

/// Список был — основная не меняется ни рукой, ни очисткой, и порядок списка её не сдвигает.
#[tokio::test]
async fn base_is_frozen_after_list() {
    let s = store("frozen").await;
    put(&s, "mexc", KEY, json!("USDC")).await.unwrap();
    put(&s, "mexc", LIST, json!(["USDT", "USDC"])).await.unwrap();
    assert_eq!(list(&s, "mexc"), ["USDC", "USDT"], "основная — первой");
    for x in [json!("USDT"), Value::Null] {
        let why = put(&s, "mexc", KEY, x).await.unwrap_err();
        assert!(why.contains("валюты биржи меняются в списке") && why.contains("смысл старых записей"), "{why}");
    }
    put(&s, "mexc", KEY, json!("USDC")).await.expect("то же значение — не изменение");
    // Основную убрали из списка: пары к ней не торгуются, а записи без подписи читаются по ней.
    put(&s, "mexc", LIST, json!(["USDT"])).await.unwrap();
    assert_eq!((list(&s, "mexc"), vq::name(&s, at("mexc"), &Cash::Base).unwrap()), (vec!["USDT".to_string()], "USDC".to_string()));
    assert!(vq::tag(&s, at("mexc"), "USDC").is_err());
    // Соседняя биржа без списка меняется как раньше.
    put(&s, "bingx", KEY, json!("USDT")).await.unwrap();
    put(&s, "bingx", KEY, json!("USDC")).await.unwrap();
}

/// О16: список удалён, бот перезапущен — часть возврата без подписи валюты по-прежнему в прежней валюте.
#[tokio::test]
async fn base_is_frozen_after_list_removed() {
    let d = folder("removed");
    let s = open(&d).await;
    put(&s, "mexc", KEY, json!("USDC")).await.unwrap();
    put(&s, "mexc", LIST, json!(["USDT", "USDC"])).await.unwrap();
    put(&s, "mexc", LIST, Value::Null).await.unwrap();
    drop(s);
    let s = open(&d).await;
    assert_eq!(list(&s, "mexc"), ["USDC"]);
    put(&s, "mexc", KEY, json!("USDT")).await.unwrap_err();
    assert_eq!(vq::name(&s, at("mexc"), &Cash::default()).unwrap(), "USDC");
}

/// Откат: прежняя сборка отметки не знает и пишет настройку прямо в базу. Возвращает хранилище новой сборки после этого.
async fn after_rollback(d: &std::path::Path, now: Option<&str>) -> Store {
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let now = now.map(|t| json!(t).to_string());
    db.call(move |c| match now {
        Some(v) => c.execute("UPDATE settings SET value=?1 WHERE name='venue.quote_asset' AND scope='venue:mexc'", [v]),
        None => c.execute("DELETE FROM settings WHERE name='venue.quote_asset' AND scope='venue:mexc'", []),
    })
    .await
    .unwrap();
    open(d).await
}

/// О1: откат → сменили основную → вернулись. Причина названа, вернуть можно, поставить другую — нет.
#[tokio::test]
async fn base_can_be_restored_to_mark() {
    let d = folder("restore");
    let s = open(&d).await;
    put(&s, "mexc", KEY, json!("USDC")).await.unwrap();
    put(&s, "mexc", LIST, json!(["USDC", "USDT"])).await.unwrap();
    assert_eq!(vq::drift(&s, "mexc"), None);
    drop(s);
    let s = after_rollback(&d, Some("USDT")).await;
    let why = vq::drift(&s, "mexc").unwrap();
    assert!(why.contains("— USDT, а старые записи биржи — в USDC") && why.contains("новых сделок"), "{why}");
    put(&s, "mexc", KEY, json!("FDUSD")).await.unwrap_err();
    // Файл с прежней валютой тоже её возвращает.
    let r = import(&s, &[(KEY, "mexc", json!("USDC"))]).await;
    assert!(r.failed.is_empty() && r.notes.is_empty(), "{:?}", r.notes);
    assert_eq!((vq::drift(&s, "mexc"), list(&s, "mexc").len()), (None, 2));
    put(&s, "mexc", KEY, json!("USDT")).await.unwrap_err();
}

/// О1: там же настройку очистили — её можно задать снова, и список сохраняется: основная — из отметки, а не первая из списка.
#[tokio::test]
async fn cleared_base_is_not_a_dead_end() {
    for by_list in [false, true] {
        let d = folder(&format!("cleared-{by_list}"));
        let s = open(&d).await;
        put(&s, "mexc", KEY, json!("USDC")).await.unwrap();
        put(&s, "mexc", LIST, json!(["USDC", "USDT"])).await.unwrap();
        drop(s);
        let s = after_rollback(&d, None).await;
        assert!(vq::drift(&s, "mexc").unwrap().contains("не задана"));
        put(&s, "mexc", KEY, json!("USDT")).await.unwrap_err();
        if by_list {
            put(&s, "mexc", LIST, json!(["USDT", "USDC", "FDUSD"])).await.unwrap();
        } else {
            put(&s, "mexc", KEY, json!("USDC")).await.unwrap();
        }
        assert_eq!((vq::base(&s, at("mexc")).unwrap().as_str(), vq::drift(&s, "mexc")), ("USDC", None));
    }
}

/// М1: валюту убрали из списка, её K остался — импорт пропускает эту строку, остальные принимает.
#[tokio::test]
async fn import_keeps_good_k_lines() {
    let s = store("import-k").await;
    let k = json!(["USDC 0.9997", "FDUSD 1.001"]);
    let r = import(&s, &[(LIST, "mexc", json!(["USDT", "USDC"])), (K, "mexc", k)]).await;
    assert!(r.failed.is_empty() && r.notes[0].contains("FDUSD пропущены"), "{:?} {:?}", reasons(&r), r.notes);
    assert!(vq::k_of(&s, "mexc", "USDC").is_some() && vq::k_of(&s, "mexc", "FDUSD").is_none());
}

/// Отметку «список был» ставит только список; человеку и в файл она не видна.
#[tokio::test]
async fn mark_is_not_for_people() {
    let s = store("mark").await;
    put(&s, "mexc", LIST, json!(["USDT", "USDC"])).await.unwrap();
    assert_eq!(vq::fixed(&s, "mexc").as_deref(), Some("USDT"));
    for x in [json!("USDC"), Value::Null] {
        assert!(put(&s, "mexc", FIXED, x).await.unwrap_err().contains("служебная отметка"));
    }
    // Прежняя сборка отметку выгружает: импорт её пропускает, а не жалуется.
    let r = import(&s, &[(FIXED, "mexc", json!("USDC"))]).await;
    assert!(r.failed.is_empty() && r.notes[0].contains("служебная отметка"), "{:?}", r.notes);
    assert_eq!(vq::fixed(&s, "mexc").as_deref(), Some("USDT"));
    let names: Vec<String> = s.shown().into_iter().map(|x| x.0).collect();
    assert!(names.iter().any(|n| n == LIST) && !names.iter().any(|n| n == FIXED));
    let schema = arb::api::settings::schema().await.0;
    let shown = |n: &str| schema["settings"].as_array().unwrap().iter().any(|x| x["name"] == n);
    assert!([LIST, K_MANUAL, K, K_REFRESH].into_iter().all(shown) && !shown(FIXED));
}

/// Неверный список и коэффициент — отказ с причиной; неверный список ничего за собой не оставляет.
#[tokio::test]
async fn wrong_values_are_refused() {
    let s = store("wrong").await;
    for (x, why) in [
        (json!([]), "Список валют пуст"),
        (json!(["USDT", "USDT"]), "USDT указана дважды"),
        (json!(["usdt"]), "не тикер валюты"),
        (json!("USDT"), "Ожидается список"),
    ] {
        let e = put(&s, "mexc", LIST, x).await.unwrap_err();
        assert!(e.contains(why), "{e}");
        assert!(s.all().is_empty(), "ни основной валюты, ни отметки");
    }
    put(&s, "mexc", LIST, json!([" USDT ", "USDC"])).await.expect("пробел по краям — не ошибка");
    assert_eq!(list(&s, "mexc"), ["USDT", "USDC"]);
    s.set("dex.net_currency", venue("base_dex"), Some(json!("DUSD")), "тест").await.unwrap();
    for (x, why) in [
        ("USDC", "нужно «ТИКЕР число»"),
        ("USDC 0", "больше нуля"),
        ("USDC 0,99", "не число"),
        ("USDT 1", "всегда 1"),
        ("FDUSD 1", "нет ни в списке биржи"),
    ] {
        let e = put(&s, "mexc", K, json!([x])).await.unwrap_err();
        assert!(e.contains(why), "{x}: {e}");
    }
    put(&s, "mexc", K, json!(["USDC 0.9998", "DUSD 1.001"])).await.expect("валюта сети годна и вне списка");
}

/// С11: галочка по умолчанию выключена, период — 3 часа, коэффициент у каждой биржи свой.
#[tokio::test]
async fn manual_k_is_off_and_period_is_three_hours() {
    let s = store("k").await;
    for v in ["mexc", "bingx"] {
        put(&s, v, LIST, json!(["USDT", "USDC"])).await.unwrap();
    }
    assert!(!vq::manual(&s, "mexc"));
    assert_eq!(vq::refresh_s(&s, at("mexc")), 3 * 60 * 60);
    put(&s, "mexc", K_MANUAL, json!(true)).await.unwrap();
    put(&s, "mexc", K, json!(["USDC 0.9998"])).await.unwrap();
    assert_eq!((vq::manual(&s, "mexc"), vq::manual(&s, "bingx")), (true, false));
    assert_eq!((vq::k_of(&s, "mexc", "USDC"), vq::k_of(&s, "bingx", "USDC")), ("0.9998".parse().ok(), None));
    s.set(K_REFRESH, Scope::Global, Some(json!(600)), "тест").await.unwrap();
    put(&s, "mexc", K_REFRESH, json!(60)).await.unwrap();
    assert_eq!((vq::refresh_s(&s, at("mexc")), vq::refresh_s(&s, at("bingx"))), (60, 600));
    let text = catalog::find(K_MANUAL).unwrap().description;
    assert!(text.starts_with("Ручной коэффициент USDC/USDT"), "название дал владелец");
}

/// С6: у DEX валюта одна.
#[tokio::test]
async fn dex_has_no_list() {
    let s = store("dex").await;
    s.venue_kinds().set([("base_dex".to_string(), VenueKind::Dex), ("mexc".to_string(), VenueKind::Cex)]);
    for (name, x) in [(LIST, json!(["USDC"])), (K, json!(["USDC 1"])), (K_MANUAL, json!(true)), (K_REFRESH, json!(60))] {
        assert!(put(&s, "base_dex", name, x).await.unwrap_err().contains("валюта у неё одна"));
    }
    assert!(s.all().is_empty());
}

/// Файл прежней сборки: только venue.quote_asset.
#[tokio::test]
async fn import_old_file() {
    let s = store("import-old").await;
    // Списка в базе нет — как раньше.
    put(&s, "mexc", KEY, json!("USDT")).await.unwrap();
    let r = import(&s, &[(KEY, "mexc", json!("USDC"))]).await;
    assert!(r.failed.is_empty() && r.notes.is_empty());
    assert!(!vq::is_set(&s, "mexc"));
    assert_eq!(list(&s, "mexc"), ["USDC"]);
    // Список есть: он становится из одной валюты файла, смысл старых записей прежний.
    let file = [(KEY, "bingx", json!("USDC"))];
    put(&s, "bingx", KEY, json!("USDT")).await.unwrap();
    put(&s, "bingx", LIST, json!(["USDT", "USDC"])).await.unwrap();
    let r = import(&s, &file).await;
    assert!(r.failed.is_empty() && r.notes[0].contains("теперь одна валюта USDC"), "{:?}", r.notes);
    assert_eq!(r.applied[0].name, LIST);
    assert_eq!((list(&s, "bingx").join(","), vq::base(&s, at("bingx")).unwrap()), ("USDC".to_string(), "USDT".to_string()));
    // Список был и удалён — основную уже не изменить, поэтому тоже через список.
    put(&s, "bingx", LIST, Value::Null).await.unwrap();
    assert!(import(&s, &file).await.failed.is_empty());
    assert_eq!((list(&s, "bingx").join(","), vq::base(&s, at("bingx")).unwrap()), ("USDC".to_string(), "USDT".to_string()));
}

/// В файле и список, и venue.quote_asset: сильнее список; коэффициент принимается, хотя стоит в файле раньше списка.
#[tokio::test]
async fn import_both_list_wins() {
    let s = store("import-both").await;
    let file = [
        (K, "mexc", json!(["USDC 0.9997"])),
        (KEY, "mexc", json!("USDC")),
        (LIST, "mexc", json!(["USDT", "USDC"])),
        (K_MANUAL, "mexc", json!(true)),
    ];
    put(&s, "mexc", KEY, json!("USDT")).await.unwrap();
    let r = import(&s, &file).await;
    assert!(r.failed.is_empty(), "{:?}", reasons(&r));
    assert!(r.notes[0].contains("осталась USDT"), "{:?}", r.notes);
    assert_eq!((vq::base(&s, at("mexc")).unwrap().as_str(), list(&s, "mexc").len()), ("USDT", 2));
    assert!(vq::manual(&s, "mexc") && vq::k_of(&s, "mexc", "USDC").is_some());
    // Чистая база (перенос на новый сервер): основная — из файла, а не первая из списка.
    let s = store("import-fresh").await;
    assert!(import(&s, &file).await.failed.is_empty());
    assert_eq!(vq::base(&s, at("mexc")).unwrap(), "USDC");
}

/// Экспорт и импорт на чистую базу дают те же валюты.
#[tokio::test]
async fn export_round_trip() {
    let s = store("export").await;
    put(&s, "mexc", KEY, json!("USDC")).await.unwrap();
    put(&s, "mexc", LIST, json!(["USDT"])).await.unwrap();
    put(&s, "mexc", K_MANUAL, json!(true)).await.unwrap();
    s.set(K_REFRESH, Scope::Global, Some(json!(3600)), "тест").await.unwrap();
    let to = store("export-to").await;
    let rows = s.shown().into_iter().map(|(name, sc, x)| Entry { name, scope: sc.to_key(), value: fmt::json_to_toml(&x).unwrap() });
    let mut r = Report::default();
    apply(&to, rows.collect(), false, &mut r).await.unwrap();
    assert!(r.failed.is_empty(), "{:?}", reasons(&r));
    let sorted = |s: &Store| {
        let mut all: Vec<String> = s.all().iter().map(|x| format!("{x:?}")).collect();
        all.sort();
        all
    };
    assert_eq!(sorted(&to), sorted(&s));
}

/// Подсказка имён сетей: у одной валюты текст прежний, у списка — по каждой валюте.
#[tokio::test]
async fn network_hint_per_currency() {
    let (s, twin) = (store("hint").await, Twin::default());
    twin.0.nets.lock().unwrap().extend([("USDT", vec!["ERC20", "BEP20"]), ("USDC", vec!["BASE"])]);
    put(&s, ID, KEY, json!("USDT")).await.unwrap();
    let one = network_hint::text(&twin, &s).await;
    assert_eq!(one, format!("venue.bsc_network не задана — сети USDT у {ID}: BEP20, ERC20; задайте имя сети BSC из этого списка"));
    put(&s, ID, LIST, json!(["USDT", "USDC"])).await.unwrap();
    let two = network_hint::text(&twin, &s).await;
    assert!(two.starts_with(&one) && two.contains(&format!("сети USDC у {ID}: BASE")), "{two}");
}

/// Список меняет справочник пар, коэффициент — нет.
#[test]
fn list_change_rebuilds() {
    assert!(retry_on(LIST, false) && retry_on(KEY, false));
    assert!([K, K_MANUAL, K_REFRESH, FIXED].into_iter().all(|k| !retry_on(k, false)));
}
