//! Файл: tests/buy_bound_common/mod.rs
//! Что делает: общее тестов решения 591 — запись BELDEX 03.12.2026 (tests/data/bsc_ur_tip/beldex-admission.json: план
//! DEX → BingX, стакан, шаг пары, пороги) как план Calc и модель границы; запрос и признак этой покупки.
//! Кто вызывает: tests/buy_bound_591.rs, tests/buy_bound_legs_591.rs, tests/buy_bound_wait_591.rs.
//! От чего зависит: arb::core::{buy_bound, costs_types, settlement_unit}, arb::gateway::buy_bound. Моков нет.
#![allow(dead_code)]

use std::str::FromStr;

use alloy_primitives::{Address, address};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::buy_bound;
use arb::core::costs_types::{Calc, CostLine};
use arb::core::settlement_unit::UnitRatio;
use arb::core::types::{Asset, Direction, Quote, Side, TradeRequest, VenueId};
use arb::gateway::buy_bound::{Mark, Model};

/// Контракт в тестах условный: запись плана адреса монеты не несёт.
pub const COIN: Address = address!("0x00000000000000000000000000000000000be1de");
pub const DEAL: &str = "20261203165413037BELDEX";

pub fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

pub fn dec(v: &Value) -> Decimal {
    d(&v.to_string().replace('"', ""))
}

pub fn read(rel: &str) -> Value {
    let p = format!("{}/tests/data/{rel}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    serde_json::from_str(&text).unwrap()
}

pub fn beldex() -> Value {
    read("bsc_ur_tip/beldex-admission.json")
}

pub fn asset(ticker: &str) -> Asset {
    Asset {
        ticker: ticker.into(),
        chain: None,
        contract: Some(COIN),
    }
}

fn quote(side: Side, venue: &str, a: &Asset, qty: Decimal, avg: Decimal) -> Quote {
    Quote {
        venue: VenueId(venue.into()),
        asset: a.clone(),
        side,
        qty,
        fillable_qty: qty,
        avg_price: avg,
        costs: vec![],
        route: None,
        signal_route: None,
        pick: None,
        at: Utc::now(),
        cash: arb::core::types::Cash::Base,
        raw: None,
    }
}

/// План из записи сделки (ключи Calc). Приход и продажа, если их в записи нет, — весь объём (налога нет).
pub fn calc(v: &Value, ticker: &str) -> Calc {
    let (qty, invested, proceeds) = (dec(&v["qty"]), dec(&v["invested"]), dec(&v["proceeds"]));
    let or_qty = |k: &str| v.get(k).map_or(qty, dec);
    let sell_qty = or_qty("sell_qty");
    let costs = v["costs"].as_array().unwrap();
    let a = asset(ticker);
    let avg = v.get("buy_avg").map_or_else(|| invested / qty, dec);
    let zero = Decimal::ZERO;
    Calc {
        direction: Direction {
            asset: a.clone(),
            buy_on: VenueId("bsc_dex".into()),
            sell_on: VenueId("bingx".into()),
            buy_cash: arb::core::types::Cash::Base,
            sell_cash: arb::core::types::Cash::Base,
        },
        units_b_per_a: UnitRatio::IDENTITY,
        transfer_sent_a: None,
        qty,
        arrive: or_qty("arrive"),
        sell_qty,
        buy_avg: avg,
        sell_avg: proceeds / sell_qty,
        invested,
        proceeds,
        costs: costs.iter().map(line).collect(),
        costs_usdt: dec(&v["costs_usdt"]),
        profit_usd: dec(&v["profit_usd"]),
        profit_pct: zero,
        transit_s: zero,
        sigma: zero,
        sigma_check: None,
        buy_quote: quote(Side::Buy, "bsc_dex", &a, qty, avg),
        sell_quote: quote(Side::Sell, "bingx", &a, sell_qty, proceeds / sell_qty),
        at: Utc::now(),
        spend_max: invested * d("1.005"),
        buy_worst: arb::core::types::UnitPx::for_test(avg * d("1.005")),
        buy_band: false,
        spend_fee: zero,
        size: None,
        cash: None,
    }
}

fn line(v: &Value) -> CostLine {
    CostLine {
        kind: serde_json::from_value(v["kind"].clone()).unwrap(),
        stage: match v["stage"].as_str().unwrap() {
            "A" => "A",
            "B" => "B",
            _ => "прочее",
        },
        amount: dec(&v["amount"]),
        asset: v["asset"].as_str().unwrap().into(),
        usdt: v["usdt"].as_str().map(d),
        in_price: v["in_price"].as_bool().unwrap(),
        in_qty: v["in_qty"].as_bool().unwrap(),
        step: None,
    }
}

/// Модель BELDEX с порогом `min_usd` (процент — из записи); граница ещё равна средней плана.
pub fn model(min_usd: Decimal) -> Model {
    let v = beldex();
    let step = dec(&v["symbol"]["stepSize"]);
    buy_bound::model(
        &calc(&v, "BELDEX"),
        step,
        (min_usd, dec(&v["min_profit_pct"])),
    )
    .unwrap()
}

/// Модель BELDEX с порогами записи и границей при M = 20 %, деньги — с запасом.
pub fn bounded() -> Model {
    buy_bound::bound(model(d("0.05")), d("20"), d("300")).unwrap()
}

pub fn req(side: Side, m: &Model) -> TradeRequest {
    TradeRequest {
        venue: VenueId("bsc_dex".into()),
        asset: asset("BELDEX"),
        side,
        qty: m.qty,
        worst_price: arb::core::types::OwnPx::for_test(m.bound),
        deal_id: DEAL.into(),
        route: None,
        exit_position: side == Side::Sell,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

pub fn mark(m: &Model) -> Option<Mark> {
    Some(Mark {
        deal: DEAL.into(),
        contract: Some(COIN),
        model: *m,
    })
}
