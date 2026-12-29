//! Файл: core/return_wait_tests/mod.rs
//! Что делает: стенд тестов решения 681 — ядро на SQLite во временной папке, две сделки ATS из записи 25.12.2026
//! (tests/data/return_wait_2026-12-25), решившие вернуться на MEXC, и открытые выводы реестра 524. Монета, ID сделок и метки
//! выводов у каждого теста свои: карты признака, реестра и замков — общие на процесс, а тесты идут параллельно. Адрес
//! монеты условный.
//! Кто вызывает: cargo test. От чего зависит: core/test_core.rs, venue.rs, core/chain_open.rs, core/transfers.rs.

mod again;
mod data;
mod go;
mod venue;

use std::path::PathBuf;
use std::sync::Arc;

use alloy_primitives::Address;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::chain_open::Open;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;
use super::return_prep::Tries;
use crate::core::types::*;
use crate::gateway::contract::VenueKind;
use crate::settings::scope::Scope;

use venue::{Place, Stage};

/// Сколько разных монет у тестов (номер теста — номер монеты).
const COINS: u8 = 40;

/// Тикер монеты теста.
fn ticker(n: u8) -> String {
    format!("ATS{n}")
}

fn coin(n: u8) -> Asset {
    Asset { chain: None, ticker: ticker(n), contract: Some(Address::repeat_byte(n)) }
}

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

/// Сделки A и B из записи на шаге «перевод» обратно на MEXC — как их ставит «Перегон» (relay.rs).
fn pair(n: u8) -> [Deal; 2] {
    let text = include_str!("../../../tests/data/return_wait_2026-12-25/deals.json");
    let rows: Vec<Value> = serde_json::from_str(text).unwrap();
    let one = |x: &Value| {
        let s = |k: &str| x[k].as_str().unwrap().to_string();
        let way = Direction { asset: coin(n), buy_on: VenueId(s("buy_on")), sell_on: VenueId(s("sell_on")), buy_cash: crate::core::types::Cash::Base, sell_cash: crate::core::types::Cash::Base };
        let mut d = Deal::new(format!("{}{n}", s("id")), way, Value::Null, Decimal::ZERO);
        d.transfers = x["transfers"].as_array().unwrap().iter().map(|t| leg(t, n)).collect();
        d.qty = d.transfers[1].amount;
        d.at = v("bsc_dex");
        d.step = Step::Transfer;
        d.transit_to = Some(v("mexc"));
        d.dex_account = Some(DexAccountId("w1".into()));
        d
    };
    [one(&rows[0]), one(&rows[1])]
}

/// Запись перевода; метки вывода и хеша — свои у каждого теста.
fn leg(t: &Value, n: u8) -> Transfer {
    let s = |k: &str| t[k].as_str().unwrap().to_string();
    let mark = |x: String| if x.is_empty() { x } else { format!("{x}{n}") };
    Transfer {
        venue: VenueId(s("venue")),
        asset: coin(n),
        network: s("network"),
        amount: s("amount").parse().unwrap(),
        status: serde_json::from_value(t["status"].clone()).unwrap(),
        venue_ref: mark(s("venue_ref")),
        tx_hash: Some(mark(s("tx_hash"))),
        fee: None,
        updated_at: s("updated_at").parse().unwrap(),
    }
}

struct Stand {
    core: Core,
    stage: Arc<Stage>,
    path: PathBuf,
}

/// Ядро, две площадки, опрос раз в 10 мс, предел возврата `limit_s`; сделки — уже в учёте.
async fn stand(n: u8, limit_s: u64, deals: &[Deal]) -> Stand {
    let path = std::env::temp_dir().join(format!("arb-681-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let core = super::test_core::open(&path).await;
    let stage = Arc::new(Stage::default());
    let sides = [("bsc_dex", VenueKind::Dex), ("mexc", VenueKind::Cex)];
    *core.inner.kinds.write().unwrap() = sides.iter().map(|(id, k)| (v(id), *k)).collect();
    // Единицы монеты 1:1: адрес монеты теста — котируемый (снимка единиц стенду не прочитать).
    *core.inner.usdt.write().unwrap() = Ok(Address::repeat_byte(n));
    for (id, kind) in sides {
        core.inner.deps.gw.register(Arc::new(Place { id, kind, stage: stage.clone() })).await;
        let rows = Arc::new(vec![net(id, n)]);
        core.inner.networks.write().unwrap().insert(v(id), rows);
        set(&core, "venue.status_poll_ms", id, json!(10)).await;
    }
    set(&core, "transfer.max_time_s", "mexc", json!(limit_s)).await;
    for d in deals {
        super::ledger::save(&core, d).await;
    }
    Stand { core, stage, path }
}

async fn set(core: &Core, name: &str, venue: &str, val: Value) {
    let s = &core.inner.deps.settings;
    s.set(name, Scope::Venue(venue.into()), Some(val), "тест").await.unwrap();
}

/// Сеть монеты у площадки.
fn net(venue: &str, n: u8) -> CoinNetworkInfo {
    CoinNetworkInfo {
        venue: v(venue),
        asset: coin(n),
        network: if venue == "mexc" { "BSC" } else { "BEP20" }.into(),
        deposit_enabled: true,
        withdraw_enabled: true,
        withdraw_fee: None,
        withdraw_fee_pct: None,
        use_net_withdrawal_budget: false,
        withdraw_min: None,
        withdraw_max: None,
        deposit_min: None,
        deposit_confirmations: None,
        withdraw_precision: None,
        withdraw_step: None,
        updated_at: Utc::now(),
    }
}

/// Прежний вывод сделки с MEXC ещё в реестре 524 — пока держатель жив.
fn registry(d: &Deal) -> Open {
    let (key, sent) = (super::coin_account::key(&v("mexc"), d.held_asset()), &d.transfers[0]);
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
    let ticker = &d.held_asset().ticker;
    super::chain_open::open(&v("mexc"), key, &d.id, sent, sent.amount, ticker, until, Utc::now())
}

/// Признак «возврат готовится» — тем же объектом, что в transfers.rs.
fn preparing(d: &Deal) -> Tries {
    let mut t = Tries::default();
    t.prepare(&d.id, &v("mexc"));
    t
}

/// Перевод так, как его ведёт «Перегон»: монеты пришли — сделка на бирже, на шаге продажи.
async fn send(core: &Core, id: &str) -> Result<(), OpError> {
    let d = lk(&core.inner.deals).get(id).cloned().unwrap();
    let to = v("mexc");
    super::transfers::send_trade(core, id, (&d.at, &to), d.held_asset(), d.qty, &mut vec![]).await?;
    let mut d = d;
    (d.at, d.transit_to, d.step) = (to, None, Step::Selling);
    super::ledger::save(core, &d).await;
    Ok(())
}
