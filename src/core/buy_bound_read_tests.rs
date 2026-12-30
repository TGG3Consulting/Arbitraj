//! Файл: core/buy_bound_read_tests.rs
//! Что проверяет: решение 591 — order() на настоящем ядре: настройка не задана — всё как раньше; задана — граница и
//! признак; продажа не на бирже и покупка на бирже — прежние. Отказы, деньги и другие покупки кошелька —
//! buy_bound_money_tests.rs. План — запись BELDEX 03.12.2026
//! (tests/data/bsc_ur_tip/beldex-admission.json).
//! Кто вызывает: cargo test. Моков нет: ядро на своей SQLite (test_core.rs).

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::*;
use crate::core::costs_types::CostLine;
use crate::core::engine::wr;
use crate::core::settlement_unit::UnitRatio;
use crate::core::types::{Asset, DexAccountId, Direction, Quote};
use crate::gateway::events::{MarketEvent, SpotPairState};
use crate::settings::value::Scope;

fn d(v: &Value) -> Decimal {
    v.to_string().replace('"', "").parse().unwrap()
}

fn record() -> Value {
    let text = include_str!("../../tests/data/bsc_ur_tip/beldex-admission.json");
    serde_json::from_str(text).unwrap()
}

fn dir(buy: &str, sell: &str) -> Direction {
    Direction {
        asset: Asset {
            chain: None,
            ticker: "BELDEX".into(),
            contract: Some(alloy_primitives::Address::repeat_byte(0x59)),
        },
        buy_on: VenueId(buy.into()),
        sell_on: VenueId(sell.into()),
        buy_cash: crate::core::types::Cash::Base,
        sell_cash: crate::core::types::Cash::Base,
    }
}

fn plan(d_: &Direction) -> Calc {
    let v = record();
    let (qty, invested, proceeds) = (d(&v["qty"]), d(&v["invested"]), d(&v["proceeds"]));
    let quote = |side, venue: &VenueId, avg| Quote {
        venue: venue.clone(),
        asset: d_.asset.clone(),
        side,
        qty,
        fillable_qty: qty,
        avg_price: avg,
        costs: vec![],
        route: None,
        signal_route: None,
        pick: None,
        at: Utc::now(),
        cash: crate::core::types::Cash::Base,
        raw: None,
    };
    let line = |c: &Value| CostLine {
        kind: serde_json::from_value(c["kind"].clone()).unwrap(),
        stage: "A",
        amount: d(&c["amount"]),
        asset: c["asset"].as_str().unwrap().into(),
        usdt: None,
        in_price: c["in_price"].as_bool().unwrap(),
        in_qty: c["in_qty"].as_bool().unwrap(),
        step: None,
    };
    let (buy, sell, slip) = (invested / qty, proceeds / qty, Decimal::new(1005, 3));
    Calc {
        direction: d_.clone(),
        units_b_per_a: UnitRatio::IDENTITY,
        transfer_sent_a: None,
        qty,
        arrive: qty,
        sell_qty: qty,
        buy_avg: buy,
        sell_avg: sell,
        invested,
        proceeds,
        costs: v["costs"].as_array().unwrap().iter().map(line).collect(),
        costs_usdt: d(&v["costs_usdt"]),
        profit_usd: d(&v["profit_usd"]),
        profit_pct: Decimal::ZERO,
        transit_s: Decimal::ZERO,
        sigma: Decimal::ZERO,
        sigma_check: None,
        buy_quote: quote(Side::Buy, &d_.buy_on, buy),
        sell_quote: quote(Side::Sell, &d_.sell_on, sell),
        at: Utc::now(),
        spend_max: invested * slip,
        buy_worst: crate::core::types::UnitPx::for_test(buy * slip),
        buy_band: false,
        spend_fee: Decimal::ZERO,
        size: None,
        cash: None,
    }
}

async fn set(core: &Core, name: &str, scope: Scope, v: Option<&str>) {
    let s = &core.inner.deps.settings;
    s.set(name, scope, v.map(|v| json!(v)), "тест")
        .await
        .unwrap();
}

/// Ядро с биржей, двумя DEX, парой BELDEX и порогами записи.
async fn start(name: &str) -> Core {
    let id = Utc::now().timestamp_nanos_opt().unwrap();
    let path = std::env::temp_dir().join(format!("arb-591-{name}-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let kind = |v: &str, k| (VenueId(v.into()), k);
    *wr(&core.inner.kinds) = vec![
        kind("bsc_dex", VenueKind::Dex),
        kind("base_dex", VenueKind::Dex),
        kind("bingx", VenueKind::Cex),
    ];
    let v = record();
    for k in ["min_profit_usd", "min_profit_pct"] {
        set(&core, &format!("money.{k}"), Scope::Global, v[k].as_str()).await;
    }
    let sym = &v["symbol"];
    let pair = SpotPairState {
        ticker: "BELDEX".into(),
        status: 1,
        online: true,
        api_buy: true,
        api_sell: true,
        step_size: d(&sym["stepSize"]),
        min_qty: Some(d(&sym["minQty"])),
        max_qty: Some(d(&sym["maxQty"])),
        min_notional: Some(d(&sym["minNotional"])),
        max_notional: Some(d(&sym["maxNotional"])),
        order_block: None,
        price_band: None,
        cash: crate::core::types::Cash::Base,
    };
    let event = MarketEvent::SpotPairs {
        venue: VenueId("bingx".into()),
        tickers: vec!["BELDEX".into()],
        pairs: vec![pair],
        loaded_at: Utc::now(),
        cut: vec![],
    };
    crate::market_wr!(core.inner.market).apply(event);
    core
}

fn deal(c: &Calc, wallet: &str) -> Deal {
    let plan = serde_json::to_value(c).unwrap();
    let mut x = Deal::new("own".into(), c.direction.clone(), plan, c.profit_usd);
    x.dex_account = Some(DexAccountId(wallet.into()));
    x.decided_at = Some(Utc::now());
    x
}

#[path = "buy_bound_money_tests.rs"]
mod money;

const CAP: Decimal = Decimal::ONE_THOUSAND;
fn dex() -> Scope {
    Scope::Venue("bsc_dex".into())
}

#[tokio::test]
async fn without_the_setting_nothing_changes() {
    let core = start("off").await;
    let c = plan(&dir("bsc_dex", "bingx"));
    let o = order(&core, &deal(&c, "w1"), &c, CAP, Some(CAP)).unwrap();
    assert!(o.worst.is_none() && o.mark.is_none() && o.tips.is_none() && o.notes.is_empty());
    let c = plan(&dir("bingx", "bsc_dex"));
    let o = order(&core, &deal(&c, "w1"), &c, CAP, Some(CAP)).unwrap();
    assert_eq!(o.worst, Some(c.own_buy_worst()));
    assert!(o.mark.is_none() && o.notes.is_empty());
}

#[tokio::test]
async fn the_setting_gives_a_bound_only_to_a_dex_buy_sold_on_an_exchange() {
    let core = start("on").await;
    set(&core, MAX, dex(), Some("20")).await;
    let c = plan(&dir("bsc_dex", "bingx"));
    let own = deal(&c, "w1");
    let o = order(&core, &own, &c, CAP, Some(CAP)).unwrap();
    let mark = o.mark.unwrap();
    assert_eq!(
        (mark.deal.as_str(), mark.contract),
        ("own", c.direction.asset.contract)
    );
    assert_eq!(o.worst.map(|w| w.get()), Some(mark.model.bound));
    let over = (mark.model.bound / c.buy_avg - Decimal::ONE) * Decimal::ONE_HUNDRED;
    assert_eq!(over.round_dp(4), Decimal::new(14487, 4));
    assert_eq!(o.notes.len(), 1, "{:?}", o.notes);
    // Допуск квотера меньше настройки — ещё одна строка, граница та же.
    set(&core, "dex.quoter_max_diff_pct", dex(), Some("0.5")).await;
    let again = order(&core, &own, &c, CAP, None).unwrap();
    assert!(again.worst == o.worst && again.notes[1].contains("dex.quoter_max_diff_pct = 0.5%"));
    // Продажа на DEX и покупка на бирже — как без настройки.
    let two = plan(&dir("bsc_dex", "base_dex"));
    let o = order(&core, &deal(&two, "w1"), &two, CAP, Some(CAP)).unwrap();
    assert!(o.worst.is_none() && o.mark.is_none() && o.notes.len() == 1);
    let cex = plan(&dir("bingx", "bsc_dex"));
    let o = order(&core, &deal(&cex, "w1"), &cex, CAP, Some(CAP)).unwrap();
    assert!(o.worst == Some(cex.own_buy_worst()) && o.mark.is_none() && o.notes.is_empty());
}
