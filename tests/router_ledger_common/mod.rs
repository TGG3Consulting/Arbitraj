//! Файл: tests/router_ledger_common/mod.rs
//! Что делает: решение 580 — общее для тестов RouterLedger на записях SashimiSwap Ethereum (блок 26 494 988, один
//! state_root): чтение реестра 83 пар (учёт, касса Router02 router_balances) и покупок/продаж кошельков, окружение на
//! настоящей SQLite с профилем sashimiswap из config/first_run_dex.json, запись пары с состоянием PoolState::Ledger,
//! нога маршрута. Моков нет: все числа — из записей tests/data/first_run_dex_2026-11-26/sashimi_ethereum_*.json.gz.
//! Кто вызывает: tests/router_ledger_ethereum.rs, tests/router_ledger_cash.rs.
//! От чего зависит: arb::venues::bsc_dex (ctx, pools, quote), arb::settings, flate2, config/first_run_dex.json.
#![allow(dead_code)]

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::Value;
use tokio::sync::broadcast;

use arb::core::types::pool_ledger::LedgerState;
use arb::core::types::{Pool, PoolRef, PoolState, VenueId};
use arb::settings::scope::Scope;
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::{families, registry::Entry};
use arb::venues::bsc_dex::quote::{route_calc::Leg, select::Usable};

/// Пара SashimiSwap UNI/WETH, на которой живой бот показал ложные 27 700 WETH (brief.md).
pub const UNI_WETH: &str = "0xe24b430952bdb793b0e6753d14c4fec9b8a41813";

/// Распакованная запись gzip JSON. Ошибок нет (тест падает).
pub fn archive(raw: &[u8]) -> Value {
    serde_json::from_reader(flate2::read::GzDecoder::new(raw)).unwrap()
}

/// Реестр 83 пар и кассы Router02 на блоке 26 494 988.
pub fn registry() -> Value {
    archive(include_bytes!("../data/first_run_dex_2026-11-26/sashimi_ethereum_registry.json.gz"))
}

/// Покупки и обратные продажи кошельков на том же блоке.
pub fn wallets() -> Value {
    archive(include_bytes!("../data/first_run_dex_2026-11-26/sashimi_ethereum_wallets.json.gz"))
}

/// Число записи (десятичное или 0x…). Ошибок нет.
pub fn units(v: &Value) -> U256 {
    let s = v.as_str().unwrap();
    match s.strip_prefix("0x") {
        Some(h) => U256::from_str_radix(h, 16).unwrap(),
        None => s.parse().unwrap(),
    }
}

/// Адрес записи. Ошибок нет.
pub fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Пара реестра по адресу. Ошибок нет.
pub fn pool<'a>(d: &'a Value, at: &str) -> &'a Value {
    d["pools"].as_array().unwrap().iter().find(|m| m["pool"] == at).unwrap()
}

/// Касса Router02 по токену (router_balances записи; токен обязан быть в записи). Ошибок нет.
pub fn cash(d: &Value, token: &Value) -> U256 {
    units(&d["router_balances"][token.as_str().unwrap()])
}

/// Окружение на настоящей SQLite с настройками профиля sashimiswap (config/first_run_dex.json), вид — `kind`.
pub async fn ctx(tag: &str, kind: &str) -> Ctx {
    let d = std::env::temp_dir().join(format!("arb-ledger-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = arb::settings::store::Store::load(db, changes, journal.clone()).await.unwrap();
    let c = Ctx {
        raw: RawLog::start(d.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: arb::venues::bsc_dex::ctx::Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    };
    let rows: Vec<Value> = serde_json::from_str(include_str!("../../config/first_run_dex.json")).unwrap();
    let row = rows.iter().find(|r| r["id"] == "sashimiswap" && r["chain_id"] == 1).unwrap();
    for (k, v) in row["settings"].as_object().unwrap() {
        let v = if k == "dex.kind" { Value::from(kind) } else { v.clone() };
        c.settings.set(k, Scope::Dex("sashimiswap".into()), Some(v), "тест").await.unwrap();
    }
    c
}

/// Запись пары реестра с PoolState::Ledger: учёт = reserves, касса = router_balances Router02, вид `kind`.
/// Монета записи — token0, встречный — token1 (направление тест задаёт токеном входа).
pub fn entry(d: &Value, m: &Value, kind: &str) -> Entry {
    let f = families::make("sashimiswap", kind).unwrap();
    let t = m["tokens"].as_array().unwrap();
    let (t0, t1) = (addr(&t[0]), addr(&t[1]));
    assert!(t0 < t1, "порядок токенов пары");
    let r = m["reserves"].as_array().unwrap();
    let state = LedgerState::read(
        [units(&r[0]), units(&r[1])],
        [cash(d, &t[0]), cash(d, &t[1])],
        d["height"].as_u64().unwrap(),
        addr(&d["origin"]["router"]),
    );
    Entry {
        family: f,
        pool: Pool {
            venue: VenueId("eth_dex".into()),
            family: f.id.into(),
            kind: f.kind,
            reference: PoolRef::Contract(addr(&m["pool"])),
            token0: t0,
            token1: t1,
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            hooks: None,
            state: PoolState::Ledger(Box::new(state)),
            block: d["height"].as_u64().unwrap(),
            received_at: Utc::now(),
        },
        ticker: "SASHIMI".into(),
        coin: t0,
        usdt: t1,
        key: None,
        ticks: None,
        bins: None,
        synced_block: d["height"].as_u64().unwrap(),
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    }
}

/// Нога маршрута без крючка и налога; десятичность 0 — суммы маршрута в минимальных единицах записи.
pub fn leg(e: &Entry, token_in: Address, token_out: Address) -> Leg {
    Leg {
        entry: e.clone(),
        usable: Usable { one_share_only: false, gas: 100_000, hook_pct: Decimal::ZERO, tax_pct: Decimal::ZERO, hook: Default::default() },
        token_in,
        token_out,
        dec_in: 0,
        dec_out: 0,
    }
}
