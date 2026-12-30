//! Файл: tests/quote_switch_542.rs
//! Что делает: решение 542, часть ядра — смена venue.quote_asset биржи сбрасывает её подписку (core/quote_switch.rs,
//! sub_state.rs invalidate): список монет биржи от валюты не зависит, и без сброса пересборка не подписывала бы биржу
//! заново (тот же список — «подписана ровно на это»), биржа оставалась бы на парах прежней валюты до срока
//! venue.symbols_refresh_s (живой случай Gate 16.12.2026). Проверяется на настоящем ядре (Core::start, без площадок в
//! шлюзе, без сети): смена у биржи — подписки нет (следующая пересборка подпишет заново), смена у площадки DEX и другая
//! настройка биржи — подписка не тронута; смена во время идущей подписки — её итог не запоминается.
//! Шаги идут без ожиданий между ними (тест на одном потоке): фоновые задачи ядра состояние подписок не меняют.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (quote_switch, sub_state, Core::start), arb::settings::live::Change, SQLite.

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::core::Core;
use arb::core::deps::Deps;
use arb::core::quote_switch;
use arb::core::types::{Pair, VenueId};
use arb::gateway::contract::VenueKind;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::live::Change;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;

fn v(s: &str) -> VenueId {
    VenueId(s.to_string())
}

/// Монета подписки (тикер; сети и адреса для состояния подписок не нужно).
fn cake() -> Vec<Pair> {
    vec![Pair::for_test_coin("CAKE")]
}

/// Изменение настройки площадки: имя, площадка, было → стало.
fn change(name: &str, venue: &str, old: Value, new: Value) -> Change {
    Change {
        name: name.to_string(),
        scope: Scope::Venue(venue.to_string()),
        old: Some(old),
        new: Some(new),
        by: "тест".into(),
        at: Utc::now(),
    }
}

/// Ядро без площадок в шлюзе; виды площадок: gate — биржа, bsc_dex — DEX.
async fn core() -> Core {
    let d = std::env::temp_dir().join(format!("arb-q542-core-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        journal: journal.clone(),
    };
    let core = Core::start(Deps {
        gw: Registry::new(),
        settings,
        journal,
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: d.clone(),
    })
    .await;
    *core.inner.kinds.write().unwrap() =
        vec![(v("bsc_dex"), VenueKind::Dex), (v("gate"), VenueKind::Cex)];
    core
}

#[tokio::test]
async fn quote_change_resubscribes_cex_only() {
    let core = core().await;
    let subs = |f: &mut dyn FnMut(&mut arb::core::sub_state::SubState)| {
        f(&mut core.inner.subs.lock().unwrap());
    };
    for id in ["gate", "bsc_dex"] {
        subs(&mut |s| {
            assert!(s.begin(&v(id), if id == "gate" { VenueKind::Cex } else { VenueKind::Dex }, &cake(), &[]));
            s.done(&v(id), (cake(), vec![]), Ok(()));
        });
    }
    // Другая настройка биржи и смена у площадки DEX — подписка не тронута.
    quote_switch::on_setting(
        &core,
        &change("venue.symbols_refresh_s", "gate", json!(60), json!(3600)),
    );
    quote_switch::on_setting(
        &core,
        &change("venue.quote_asset", "bsc_dex", json!("USDT"), json!("USDC")),
    );
    subs(&mut |s| {
        assert!(
            !s.begin(&v("gate"), VenueKind::Cex, &cake(), &[]),
            "gate: тот же список — без подписки"
        );
        assert!(
            !s.begin(&v("bsc_dex"), VenueKind::Dex, &cake(), &[]),
            "bsc_dex: тот же список — без подписки"
        );
    });
    // Смена валюты биржи — подписки нет, следующая пересборка подписывает тот же список заново.
    quote_switch::on_setting(
        &core,
        &change("venue.quote_asset", "gate", json!("USDT"), json!("USDC")),
    );
    subs(&mut |s| {
        assert!(s.have(&v("gate")).is_none());
        assert!(
            s.begin(&v("gate"), VenueKind::Cex, &cake(), &[]),
            "после смены валюты — подписка заново"
        );
    });
    // Смена во время идущей подписки (начата выше) — её итог не запоминается.
    quote_switch::on_setting(
        &core,
        &change("venue.quote_asset", "gate", json!("USDC"), json!("USDT")),
    );
    subs(&mut |s| {
        s.done(&v("gate"), (cake(), vec![]), Ok(()));
        assert!(
            s.have(&v("gate")).is_none(),
            "итог подписки по прежней валюте не запомнен"
        );
        assert!(s.begin(&v("gate"), VenueKind::Cex, &cake(), &[]));
        s.done(&v("gate"), (cake(), vec![]), Ok(()));
        assert!(
            !s.begin(&v("gate"), VenueKind::Cex, &cake(), &[]),
            "подписан по новой валюте — без повтора"
        );
    });
}
