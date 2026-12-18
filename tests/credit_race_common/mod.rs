//! Файл: tests/credit_race_common/mod.rs
//! Что делает: общее для тестов решения 575 на выгрузке сервера 11.12.2026 (tests/data/credit_race_2026-12-11/,
//! README.md там): ядро на SQLite с настройками того дня, ожидание перевода сделки binance → bsc_dex (как
//! transfers.rs: register, set_account, set_chain), поступление из записанной квитанции BSC и Replay — биржа-отправитель,
//! которая отдаёт записанный ответ истории выводов Binance. Ответ выдаётся по сигналу `gate`, а не по времени: момент
//! ответа задаёт тест (время записи — в проверках разницы), очередь — признаки gateway/request_start.rs, как у адаптера.
//! Кто вызывает: tests/core_credit_race.rs, tests/core_credit_race_units.rs, tests/core_credit_seen_575.rs.
//! От чего зависит: arb::core, arb::gateway, arb::settings, arb::storage.
#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;
use tokio::sync::{Notify, broadcast};

use arb::core::Core;
use arb::core::credit_watch::{self, Ticket};
use arb::core::deps::Deps;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::registry::Registry;
use arb::gateway::request_start;
use arb::notify::dispatch::Notifier;
use arb::settings::{store::Store, value::Scope};
use arb::storage::{db::Db, journal::Journal};

pub const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/credit_race_2026-12-11"
);

/// Строки JSONL файла выгрузки.
pub fn lines(file: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(format!("{DATA}/{file}")).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// Ядро во временной папке с настройками сервера 11.12 (settings.json выгрузки).
pub async fn start(name: &str) -> Core {
    let d = std::env::temp_dir().join(format!("arb-516-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone())
        .await
        .unwrap();
    let rows: Value =
        serde_json::from_str(&std::fs::read_to_string(format!("{DATA}/settings.json")).unwrap())
            .unwrap();
    for r in rows.as_array().unwrap() {
        let scope = Scope::from_key(r["scope"].as_str().unwrap()).unwrap();
        let name = r["name"].as_str().unwrap();
        settings
            .set(name, scope, Some(r["value"].clone()), "выгрузка 11.12")
            .await
            .unwrap();
    }
    let notifier = Notifier {
        http: reqwest::Client::new(),
        settings: settings.clone(),
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        journal: journal.clone(),
    };
    Core::start(Deps {
        gw: Registry::new(),
        settings,
        journal,
        notifier,
        db,
        changes,
        buffer: 64,
        data_dir: d.to_path_buf(),
    })
    .await
}

/// Записанная квитанция BSC по префиксу хеша: (хеш, токен, сумма при 18 знаках, кошелёк получателя).
pub fn receipt(prefix: &str) -> (String, Asset, Decimal) {
    let r = lines("bsc_dex_receipts.jsonl")
        .into_iter()
        .find(|r| r["hash"].as_str().unwrap().starts_with(prefix))
        .unwrap();
    let log = &r["transfer_logs"][0];
    let units = u128::from_str_radix(
        log["value_hex"].as_str().unwrap().trim_start_matches("0x"),
        16,
    )
    .unwrap();
    let asset = Asset {
        chain: None,
        ticker: "QNTB".into(),
        contract: log["token"].as_str().unwrap().parse().ok(),
    };
    (
        r["hash"].as_str().unwrap().into(),
        asset,
        Decimal::from_i128_with_scale(units as i128, 18),
    )
}

/// Поступление на кошелёк сделки (событие Transfer из квитанции).
pub fn deposit(hash: &str, asset: &Asset, delta: Decimal) -> BalanceChange {
    log_index: None,
    BalanceChange {
        log_index: None,
        venue: VenueId("bsc_dex".into()),
        asset: asset.clone(),
        delta,
        kind: BalanceKind::Deposit,
        own: false,
        tx_hash: Some(hash.into()),
        at: Utc::now(),
        source: "Transfer из записанной квитанции 11.12".into(),
        account: Some(DexAccountId("binance".into())),
    }
}

/// Ожидание перевода сделки binance → bsc_dex, вооружённое с `since` (как transfers.rs).
pub fn ticket(
    core: &Core,
    deal: &str,
    asset: &Asset,
    amount: Decimal,
    since: DateTime<Utc>,
) -> Ticket {
    let t = credit_watch::register(
        core,
        deal,
        &venue("binance"),
        &venue("bsc_dex"),
        asset,
        amount,
    );
    t.set_account(Some(DexAccountId("binance".into())));
    t.set_chain(since);
    t
}

pub fn venue(id: &str) -> VenueId {
    VenueId(id.into())
}

/// Записанные ответы истории выводов по withdrawOrderId: (время получения, мс эпохи; запись).
pub fn history(order: &str) -> Vec<(i64, Value)> {
    lines("binance_withdraw_history.jsonl")
        .into_iter()
        .filter_map(|r| {
            let m: Value = serde_json::from_str(r["m"].as_str().unwrap()).unwrap();
            let rec = m
                .as_array()?
                .iter()
                .find(|x| x["withdrawOrderId"] == order)?
                .clone();
            Some((r["t"].as_i64().unwrap(), rec))
        })
        .collect()
}

#[allow(unused_imports)]
pub use replay_venue::{Replay, created_with};

pub fn shared(r: &Arc<Replay>) -> Arc<dyn Venue> {
    r.clone()
}

#[path = "replay_venue.rs"]
mod replay_venue;

#[path = "race_case.rs"]
mod race_case;
#[allow(unused_imports)]
pub use race_case::*;
