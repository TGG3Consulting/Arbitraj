//! Файл: tests/dexdex_apart_667.rs
//! Что проверяет: решение 667 — круг DEX ↔ DEX и сделки с биржами не останавливают друг друга. Настоящие ядро и SQLite во временной
//! папке, убытки — записанные сделки отчёта 05.11 (tests/data/report_2026-11-05/deals.csv: MEXC WKC −7,9757, MEXC ALEO −0,4853);
//! кругом запись становится сменой площадок на «DEX и DEX» — число то же:
//! - общий лимит дня: своего у кругов нет — убыток круга ставит «Стоп» всем, как раньше; задан — круг стоит один, биржи торгуют, и
//!   убыток бирж круга не останавливает; «Стоп» человека действует на всех; «Сбросить лимит дня» считает доли верно;
//! - пауза площадки за ошибки сделок с биржами и карантин монеты по переводу круга не касаются, правило шлюза — касается;
//! - замок монеты: свой у кошелька кругов, общий — если тот же кошелёк стоит у биржи.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, arb::settings, tests/report_common.

mod report_common;

use arb::core::auto_pause::{self, Kind};
use arb::core::coin_key::CoinKey;
use arb::core::deal::Step;
use arb::core::risk::{Mode, can_open};
use arb::core::types::{Asset, Direction, VenueId};
use arb::core::{Core, coin_ride, cycle_lock, quarantine};
use arb::gateway::contract::VenueKind;
use arb::settings::accounts::ROW_DEX_DEX;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use chrono::Utc;
use report_common::{d, deal, dir, start};
use serde_json::{Value, json};

const TOTAL: &str = "risk.max_daily_loss_total_usd";
const DEX: &str = "bsc_dex";

fn v(id: &str) -> VenueId {
    VenueId(id.into())
}

fn pair() -> Scope {
    Scope::VenueDir("dex_dex".into())
}

async fn set(st: &Store, name: &str, scope: Scope, val: Value) {
    st.set(name, scope, Some(val), "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Ядро «В работе»: биржи bingx и mexc, DEX, обязательные money.* и risk.*.
async fn core_at(name: &str) -> (Core, Store) {
    let (core, st) = start(&dir(name)).await;
    let kinds = [("bingx", VenueKind::Cex), ("mexc", VenueKind::Cex), (DEX, VenueKind::Dex)];
    *core.inner.kinds.write().unwrap() = kinds.iter().map(|(id, k)| (v(id), *k)).collect();
    st.venue_kinds().set(kinds.map(|(id, k)| (id.to_string(), k)));
    for (n, x) in [
        ("money.min_profit_usd", "0.1"),
        ("money.min_profit_pct", "0.1"),
        ("money.max_per_trade_usd", "50"),
        ("money.max_per_coin_usd", "100"),
        ("money.max_in_transit_usd", "200"),
        ("risk.max_daily_loss_usd", "100"),
        ("risk.min_bnb_balance", "0.01"),
    ] {
        set(&st, n, Scope::Global, json!(x)).await;
    }
    set(&st, "dex.gas_ticker", Scope::Venue(DEX.into()), json!("BNB")).await;
    for id in ["bingx", "mexc", DEX] {
        set(&st, "risk.max_errors_in_row", Scope::Venue(id.into()), json!(3)).await;
    }
    core.set_mode(Mode::Running).await;
    (core, st)
}

fn cake() -> Asset {
    Asset { chain: None, ticker: "CAKE".into(), contract: None }
}

/// Допуск новой сделки направления.
fn open(core: &Core, buy: &str, sell: &str) -> Result<(), String> {
    can_open(core, &Direction { asset: cake(), buy_on: v(buy), sell_on: v(sell), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base })
}

/// Допуск (сделка с биржей, круг): торгуется ли.
fn both(core: &Core) -> (bool, bool) {
    (open(core, "bingx", DEX).is_ok(), open(core, DEX, DEX).is_ok())
}

/// Закрывает записанную сделку; `circle` — кругом.
async fn close(core: &Core, k: usize, circle: bool) {
    let mut x = deal(k, if circle { "c" } else { "p" });
    if circle {
        (x.direction.buy_on, x.direction.sell_on, x.at) = (v(DEX), v(DEX), v(DEX));
    }
    arb::core::ledger::finish(core, &mut x, Step::Closed, "запись 05.11").await;
}

#[tokio::test]
async fn unset_total_of_circles_works_as_before() {
    let (core, st) = core_at("apart-old").await;
    set(&st, TOTAL, Scope::Global, json!("5")).await;
    assert_eq!(both(&core), (true, true));
    close(&core, 108, true).await;
    assert_eq!(core.control().mode, Mode::Stopped);
    assert_eq!(both(&core), (false, false));
}

#[tokio::test]
async fn a_losing_circle_stops_only_circles() {
    let (core, st) = core_at("apart-circle").await;
    set(&st, TOTAL, Scope::Global, json!("5")).await;
    set(&st, TOTAL, pair(), json!("6")).await;
    close(&core, 108, true).await;
    let r = core.control();
    assert_eq!((r.mode, r.day.result_usd), (Mode::Running, d("-7.9757")));
    assert_eq!(r.day.limit.unwrap().loss_usd, d("0"), "итог дня общий, лимит — без кругов");
    assert_eq!(both(&core), (true, false));
    let why = open(&core, DEX, DEX).unwrap_err();
    assert!(why.contains("общего лимита") && why.contains(TOTAL), "{why}");
    // Сброс лимита дня возвращает круги; дальше лимит бирж считает только их убыток.
    core.reset_daily_limit("тест").await;
    assert_eq!(both(&core), (true, true));
    close(&core, 359, false).await;
    assert_eq!(core.control().day.limit.unwrap().loss_usd, d("0.4853"));
    // Своё значение убрали — отметка сброса прежняя, общий итог снова считает всех.
    st.set(TOTAL, pair(), None, "тест").await.unwrap();
    close(&core, 0, true).await;
    assert_eq!(core.control().day.limit.unwrap().loss_usd, d("0.7453"));
}

#[tokio::test]
async fn losing_exchange_deals_stop_only_exchanges() {
    let (core, st) = core_at("apart-exchange").await;
    set(&st, TOTAL, Scope::Global, json!("5")).await;
    set(&st, TOTAL, pair(), json!("6")).await;
    close(&core, 108, false).await;
    assert_eq!(core.control().mode, Mode::Stopped);
    assert_eq!(both(&core), (false, true));
    // «Стоп» и «Пауза» человека — для всех.
    for mode in [Mode::Stopped, Mode::Paused] {
        core.set_mode(mode).await;
        assert_eq!(both(&core), (false, false), "{mode:?}");
    }
}

#[tokio::test]
async fn exchange_errors_and_transfers_do_not_stop_circles() {
    let (core, _) = core_at("apart-pause").await;
    for _ in 0..3 {
        arb::core::risk::on_error(&core, &v(DEX));
    }
    assert!(open(&core, "bingx", DEX).unwrap_err().contains("на паузе"));
    assert_eq!(both(&core), (false, true));
    // Правило шлюза «стоп площадка» — для всех сделок площадки.
    {
        let mut r = core.inner.risk.lock().unwrap();
        auto_pause::pause_venue(&mut r, &v(DEX), "правило".into(), Kind::Rule, Utc::now());
    }
    assert_eq!(both(&core), (false, false));
    core.resume_venue(&v(DEX)).await;
    assert_eq!(both(&core), (true, true));
    quarantine::set(&core, &cake(), Some("д1: перевод CAKE идёт".into()));
    assert!(open(&core, "bingx", DEX).unwrap_err().contains("карантин"));
    assert_eq!(both(&core), (false, true));
}

#[tokio::test]
async fn coin_lock_is_shared_only_with_a_shared_wallet() {
    let (core, st) = core_at("apart-lock").await;
    let a = st.accounts();
    for w in ["w1", "w2"] {
        a.add(w, w, &format!("wallet.{w}.key"), w, "тест").await.unwrap();
    }
    a.map_set("bingx", Some("w1"), "тест").await.unwrap();
    a.map_set(ROW_DEX_DEX, Some("w2"), "тест").await.unwrap();
    let key = || CoinKey::of(&cake());
    let deal = Direction { asset: cake(), buy_on: v("bingx"), sell_on: v(DEX), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    let take = |w: &str| cycle_lock::take(&core, &v(DEX), w, key());

    // Кошелёк только у кругов: круг идёт — биржевая сделка той же монеты начинается, и наоборот.
    let circle = take("w2").expect("база свободна");
    assert!(coin_ride::admit(&core, &deal).is_ok(), "круг занял монету биржам");
    assert!(take("w2").is_none(), "два круга на одной базе");
    drop(circle);
    assert!(take("w2").is_some(), "биржевая сделка заняла базу кругу");
    coin_ride::free_active(&core, &key());

    // Тот же кошелёк стоит у биржи — остаток монеты один, замок общий.
    let circle = take("w1").expect("база свободна");
    assert!(coin_ride::admit(&core, &deal).is_err());
    circle.release();
    assert!(coin_ride::admit(&core, &deal).is_ok());
    assert!(take("w1").is_none());
    coin_ride::free_active(&core, &key());
    assert!(take("w1").is_some(), "отказ оставил свой замок");
}
