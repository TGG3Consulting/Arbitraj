//! Файл: tests/net_record_532.rs
//! Что делает: решение 532 (шаг 7 плана сетей) — явная сеть записи на настоящей SQLite: (1) старая база (живая база
//! BSC, без метки) — запись живого бота без сети (tests/data/sigma_windows_2026-11-16, поле direction) — это сеть по
//! умолчанию (bsc), канонический вид None, как раньше; (2) новая база (метка storage/base_mark.rs) — та же запись без сети
//! — отказ с причиной, монета своей сети — Some(сеть); (3) ключи области «DEX»: старая база — без «@» у одной площадки,
//! новая — всегда «id@сеть», новый ключ без «@» — отказ; (4) «только Base»: в старой базе монета без сети молча Base,
//! в новой — нет: события площадки несут Some(base); (5) «BSC + Base» в новой базе — у обеих сеть явная.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{chain, chain_rec}, arb::settings (Store, dex_key), arb::storage, arb::venues::bsc_dex::ctx.
//! Моков нет.

use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::core::types::{ChainId, Direction, VenueId};
use arb::core::{chain, chain_rec};
use arb::settings::dex_key;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::venues::bsc_dex::ctx::{Ctx, Place};

const DEALS: &str = "tests/data/sigma_windows_2026-11-16/deals_sell_on_cex.jsonl";

/// Направление первой сделки выгрузки живого бота (без сети — BSC). Паника — файла нет.
fn recorded() -> Direction {
    let raw = std::fs::read_to_string(DEALS).unwrap();
    let line = raw.lines().find(|l| !l.trim().is_empty()).unwrap();
    serde_json::from_value(serde_json::from_str::<Value>(line).unwrap()["direction"].clone())
        .unwrap()
}

/// Хранилище на старой или новой базе (метка — как у main.rs при созданном файле). Возвращает: настройки, журнал, папку.
async fn store(name: &str, new_base: bool) -> (Store, Journal, std::path::PathBuf) {
    let d = std::env::temp_dir().join(format!("arb-rec-532-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("arb.sqlite")).unwrap();
    if new_base {
        db.mark_new_base().unwrap();
    }
    let (tx, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let j = Journal::new(db.clone(), jtx);
    let s = Store::load(db, tx, j.clone()).await.unwrap();
    assert_eq!(chain_rec::legacy(&s), !new_base);
    (s, j, d)
}

/// Задаёт dex.chain площадки. Паника — запись не прошла.
async fn net(s: &Store, venue: &str, c: &str) {
    let scope = Scope::Venue(venue.into());
    s.set("dex.chain", scope, Some(json!(c)), "тест")
        .await
        .unwrap();
}

/// Окружение площадки DEX без узла (как tests/process_nets_531.rs).
fn ctx(
    s: &Store,
    j: &Journal,
    d: &std::path::Path,
    id: &'static str,
    all: &'static [&'static str],
) -> Ctx {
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

/// Площадка по id. Ошибок нет.
fn v(id: &str) -> VenueId {
    VenueId(id.into())
}

/// Сеть по id. Ошибок нет.
fn c(id: &str) -> ChainId {
    ChainId(id.into())
}

/// Старая база: запись без сети — bsc (как раньше, байт в байт). Новая: та же запись — отказ с причиной.
#[tokio::test]
async fn record_without_net_is_bsc_in_old_base_and_refused_in_new() {
    let d = recorded();
    assert_eq!(d.asset.chain, None, "запись живого бота — без сети");
    let one = [v("bsc_dex")];
    let (old, _, _) = store("old", false).await;
    net(&old, "bsc_dex", "bsc").await;
    assert_eq!(chain::dex_of(&old, &one, None).unwrap(), v("bsc_dex"));
    assert_eq!(chain::of(&old, &one, &d.asset).unwrap(), c("bsc"));
    assert_eq!(chain::tag(&old, &one, &c("bsc")).unwrap(), None);
    assert_eq!(chain_rec::sole(&old, &one), Some(v("bsc_dex")));

    let (new, _, _) = store("new", true).await;
    net(&new, "bsc_dex", "bsc").await;
    let e = chain::of(&new, &one, &d.asset).unwrap_err();
    assert!(e.contains("новая база: у записи нет сети"), "{e}");
    assert!(chain::dex_of(&new, &one, None).is_err());
    assert!(chain::dex_chain(&new, &one).is_err());
    // Своя сеть — явная: монета BSC в новой базе пишется с Some(bsc), площадка находится по ней.
    assert_eq!(chain::tag(&new, &one, &c("bsc")).unwrap(), Some(c("bsc")));
    assert_eq!(
        chain::dex_of(&new, &one, Some(&c("bsc"))).unwrap(),
        v("bsc_dex")
    );
    // Выбор экрана (не запись): единственная площадка DEX процесса.
    assert_eq!(chain_rec::sole(&new, &one), Some(v("bsc_dex")));
}

/// Ключи области «DEX»: старая база — одна площадка без «@»; новая — «@сеть» всегда, ключ без «@» — отказ.
#[tokio::test]
async fn dex_keys_carry_the_net_in_new_base() {
    let (old, _, _) = store("keys-old", false).await;
    net(&old, "bsc_dex", "bsc").await;
    assert_eq!(dex_key::venue_suffix(&old, "bsc_dex", true).unwrap(), None);
    assert!(dex_key::check_net(&old, "pancakeswap-v3-bsc", &["bsc_dex".into()]).is_ok());

    let (new, _, _) = store("keys-new", true).await;
    net(&new, "bsc_dex", "bsc").await;
    assert_eq!(
        dex_key::venue_suffix(&new, "bsc_dex", true)
            .unwrap()
            .as_deref(),
        Some("@bsc")
    );
    let e = dex_key::check_net(&new, "pancakeswap-v3-bsc", &["bsc_dex".into()]).unwrap_err();
    assert!(e.contains("новая база"), "{e}");
    assert!(dex_key::check_net(&new, "pancakeswap-v3-bsc@bsc", &["bsc_dex".into()]).is_ok());
}

/// Только Base: в старой базе одна площадка — сеть по умолчанию (монета без сети молча Base); в новой — сети по умолчанию
/// нет: события и проверки площадки несут Some(base), монета без сети площадку не находит.
#[tokio::test]
async fn only_base_coin_without_net_is_not_base_in_new_base() {
    const ALL: &[&str] = &["base_dex"];
    let (old, j, d) = store("base-old", false).await;
    net(&old, "base_dex", "base").await;
    let co = ctx(&old, &j, &d, "base_dex", ALL);
    assert!(co.default_chain().unwrap());
    assert_eq!(co.asset_chain(), None);

    let (new, j, d) = store("base-new", true).await;
    net(&new, "base_dex", "base").await;
    let cn = ctx(&new, &j, &d, "base_dex", ALL);
    assert!(!cn.default_chain().unwrap());
    assert_eq!(cn.asset_chain(), Some(c("base")));
    assert_eq!(cn.dex_suffix().unwrap().as_deref(), Some("@base"));
    let one = [v("base_dex")];
    assert!(
        chain::dex_of(&new, &one, None).is_err(),
        "монета без сети — не Base молча"
    );
    assert_eq!(
        chain::dex_of(&new, &one, Some(&c("base"))).unwrap(),
        v("base_dex")
    );
}

/// BSC + Base в новой базе: dex.default_chain не нужна и не читается — у обеих площадок сеть явная, ключи «@сеть».
#[tokio::test]
async fn bsc_and_base_both_explicit_in_new_base() {
    const ALL: &[&str] = &["bsc_dex", "base_dex"];
    let (new, j, d) = store("both-new", true).await;
    net(&new, "bsc_dex", "bsc").await;
    net(&new, "base_dex", "base").await;
    let two = [v("bsc_dex"), v("base_dex")];
    for (id, want) in [("bsc_dex", "bsc"), ("base_dex", "base")] {
        let cx = ctx(&new, &j, &d, id, ALL);
        assert_eq!(cx.asset_chain(), Some(c(want)), "{id}");
        assert_eq!(cx.dex_suffix().unwrap(), Some(format!("@{want}")), "{id}");
        assert_eq!(chain::tag(&new, &two, &c(want)).unwrap(), Some(c(want)));
        assert_eq!(chain::dex_of(&new, &two, Some(&c(want))).unwrap(), v(id));
    }
    assert!(chain::dex_of(&new, &two, None).is_err());
    assert_eq!(
        chain_rec::sole(&new, &two),
        None,
        "две сети — выбора без сети нет"
    );
}
