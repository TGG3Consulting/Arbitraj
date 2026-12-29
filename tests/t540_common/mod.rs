//! Файл: tests/t540_common/mod.rs
//! Что делает: решение 540 — общие помощники tests/net_wallets_540.rs: настоящее ядро с адаптерами BingX, MEXC и двумя
//! площадками DEX (bsc_dex, base_dex — тот же адаптер со своим id, без сети) на SQLite во временной папке (новая база —
//! метка storage/base_mark.rs), кошельки без ключей (только имя секрета), выбор счёта направления.
//! Кто вызывает: tests/net_wallets_540.rs.
//! От чего зависит: arb::core (dex_account), arb::settings, arb::venues. Моков нет.

#![allow(dead_code)]

use tokio::sync::broadcast;

use arb::core::Core;
use arb::core::deps::Deps;
use arb::core::dex_account;
use arb::core::types::{Asset, DexAccountId, Direction, VenueId};
use arb::gateway::contract::VenueKind;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Place;

/// Площадки DEX процесса «BSC + Base».
pub const ALL: &[&str] = &["bsc_dex", "base_dex"];

/// Ядро: bingx, mexc, bsc_dex, base_dex; новая база — метка сразу после открытия файла (как main.rs).
pub async fn start(tag: &str, new_base: bool) -> (Core, Store) {
    let d = std::env::temp_dir().join(format!("arb-net-wallets-540-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    if new_base {
        db.mark_new_base().unwrap();
    }
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let raw = RawLog::start(d.join("raw"), settings.clone());
    let gw = Registry::new();
    let bx = arb::venues::bingx::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: reqwest::Client::new(),
        journal: journal.clone(),
        raw: raw.clone(),
        taps: Default::default(),
    };
    let mx = arb::venues::mexc::ctx::Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: reqwest::Client::new(),
        journal: journal.clone(),
        raw: raw.clone(),
        taps: Default::default(),
    };
    gw.register(std::sync::Arc::new(arb::venues::bingx::Bingx::new(bx)))
        .await;
    gw.register(std::sync::Arc::new(arb::venues::mexc::Mexc::new(mx)))
        .await;
    for id in ALL.iter().copied() {
        let c = arb::venues::bsc_dex::ctx::Ctx {
            settings: settings.clone(),
            vault: vault.clone(),
            http: reqwest::Client::new(),
            journal: journal.clone(),
            raw: raw.clone(),
            pace: Default::default(),
            failover: Default::default(),
            evm_chain: Default::default(),
            service: None,
            urgent: Default::default(),
            convert: false,
            universe: false,
            place: Place { id, all: ALL },
            chains: Default::default(),
            account: None,
            index: Default::default(),
        };
        gw.register(std::sync::Arc::new(arb::venues::bsc_dex::BscDex::new(c)))
            .await;
    }
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault,
        journal: journal.clone(),
    };
    let deps = Deps {
        gw,
        settings: settings.clone(),
        journal,
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: d,
    };
    let core = Core::start(deps).await;
    let v = |s: &str| VenueId(s.into());
    *core.inner.kinds.write().unwrap() = vec![
        (v("bingx"), VenueKind::Cex),
        (v("mexc"), VenueKind::Cex),
        (v("bsc_dex"), VenueKind::Dex),
        (v("base_dex"), VenueKind::Dex),
    ];
    (core, settings)
}

/// Направление монеты (вид площадок — из реестра; монета для выбора кошелька не важна).
pub fn dir(buy: &str, sell: &str) -> Direction {
    Direction {
        asset: Asset {
            chain: None,
            ticker: "CAKE".into(),
            contract: None,
        },
        buy_on: VenueId(buy.into()),
        sell_on: VenueId(sell.into()),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}

/// Добавляет кошельки по именам (только имя секрета; ключей нет). Возвращает: id по порядку.
pub async fn wallets(s: &Store, names: &[&str]) -> Vec<String> {
    let a = s.accounts();
    let mut out = Vec::new();
    for n in names {
        let id = a.reserve_id().await.unwrap();
        a.add(
            &id,
            n,
            &format!("wallet.{id}.key"),
            &format!("bsc_dex:{id}"),
            "тест",
        )
        .await
        .unwrap();
        out.push(id);
    }
    out
}

/// Счёт направления: ядро с шлюзом (of_direction) и без шлюза (of_direction_now) должны совпасть.
pub async fn pick(core: &Core, buy: &str, sell: &str) -> Result<Option<DexAccountId>, String> {
    let d = dir(buy, sell);
    let r = dex_account::of_direction(&core.inner.deps, &d).await;
    assert_eq!(
        dex_account::of_direction_now(core, &d),
        r.clone().ok().flatten(),
        "{buy} → {sell}"
    );
    r
}
