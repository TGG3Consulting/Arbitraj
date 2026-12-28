//! Файл: tests/mids_750_common/mod.rs
//! Что делает: решение 750 — сцена на записи tests/data/mids_bsc_2026-12-28 (scripts/record_mids_bsc.py): три пула случая SPCXB
//! (MARSCOIN — USDT в PancakeSwap V3 и Uniswap V3, общая пара V2 MARSCOIN — SPCXB) и прямой пул SPCXB — USDT на одном блоке BSC;
//! налог пары V2 по сторонам — из той же записи (один обмен, «квотер − пришло»). Вид записи пары V2 в реестре даёт сама подписка
//! (pools/market_mids.rs) по порядку списка промежуточных.
//! built — сделка записи живой сборкой бота: пути долей (exec/dry_paths.rs live_paths → exec/live.rs), шаги, минимумы, данные.
//! Кто вызывает: tests/mids_750_*.rs. От чего зависит: tests/route_common, arb::venues::bsc_dex.
#![allow(dead_code)]

use alloy_primitives::{Address, U256, address};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{
    Asset, CheckState, CoinCheck, DexRoute, PoolRef, RouteHop, RouteLeg, RouteMode, Side, TokenTaxes, TradeRequest, VenueId,
};
use arb::gateway::errors::GatewayResult;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::state::PoolTaxes;
use arb::venues::bsc_dex::exec::chain::{self, Step};
use arb::venues::bsc_dex::exec::{dry_paths, leg_min};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::{families, market_mids};
use arb::venues::bsc_dex::quote::path::Path;
use arb::venues::bsc_dex::quote::via::Via;

use crate::route_common;

pub const DIR: &str = "tests/data/mids_bsc_2026-12-28";
pub const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");
pub const MARS: Address = address!("0xfe189e97832da1573e4e4ff034f4ffc3a15c7777");
pub const SPCXB: Address = address!("0xbe9d156892e55e7154bcd3cb0fea677f9d3103e1");
pub const PCS: PoolRef = PoolRef::Contract(address!("0x14ca9d552ed2cf0d5dfd1f89bc6793a464e2ed16"));
pub const UNI: PoolRef = PoolRef::Contract(address!("0xeee6c8b83be11e53388227f161ba9c0962e785df"));
pub const PAIR: PoolRef = PoolRef::Contract(address!("0x94f3ed36706c746ad59fadcaf271b7431ab1d8f1"));
/// Прямой пул SPCXB — USDT (Uniswap V3): курс SPCXB и обратное направление.
pub const BACK: PoolRef = PoolRef::Contract(address!("0x51a45a72cc96ca3ba615e25e80a6af2740ae2e2d"));

/// Разбор файла записи. Ошибок нет — паника теста на битой записи.
pub fn json_of(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{DIR}/{name}.json")).unwrap()).unwrap()
}

pub fn dec(v: &Value) -> Decimal {
    v.as_str().unwrap().parse().unwrap()
}

pub fn units(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

/// Единицы токена (у всех трёх монет записи 18 знаков) — числом.
pub fn coins(v: &Value) -> Decimal {
    Decimal::from_i128_with_scale(v.as_str().unwrap().parse().unwrap(), 18)
}

pub fn asset(ticker: &str, a: Address) -> Asset {
    Asset { chain: None, ticker: ticker.into(), contract: Some(a) }
}

pub fn zero() -> TokenTaxes {
    TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO }
}

pub fn pool_taxes(buy: Decimal, sell: Decimal) -> PoolTaxes {
    PoolTaxes { one_share_only: false, buy_pct: buy, sell_pct: Some(sell), transfer_pct: Decimal::ZERO }
}

pub async fn set(p: &Parts, name: &str, v: Value) {
    p.ctx.settings.set(name, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
}

/// Проверка монеты: налоги наименьшие по её пулам — нулевые (у MARSCOIN пулы V3 без налога), как у бота.
pub fn check(p: &Parts, ticker: &str, a: Address, taxes: CheckState<TokenTaxes>) {
    p.checks.set_coin(CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: asset(ticker, a),
        taxes,
        source: "тест".into(),
        checked_at: Some(Utc::now()),
        wait: None,
    });
}

/// Факты допуска пула: газ, обе сверки с квотером, налоги по сторонам его записи.
pub fn facts(p: &Parts, r: &PoolRef, taxes: PoolTaxes) {
    p.checks.update_pool(r, |f| {
        (f.gas_buy, f.gas_sell) = (Some(120_000), Some(130_000));
        (f.gas_approve_buy, f.gas_approve_sell) = (Some(51_000), Some(52_000));
        (f.quoter.buy, f.quoter.sell) = (Some(Ok(())), Some(Ok(())));
        f.taxes = Some(taxes);
    });
}

/// Кем лежит общая пара в реестре — как решает подписка рынка (pools/market_mids.rs find по справочнику) при этом порядке списка
/// промежуточных: (монета, встречный токен).
pub fn sides_of_pair(p: &Parts, mids: &[Mid]) -> (Address, Address) {
    let found = Found {
        family: families::make("pancakeswap_v2", "pancakeswap_v2").unwrap(), reference: PAIR, token0: SPCXB, token1: MARS, coin: SPCXB,
        fee_pips: None, tick_spacing: None, bin_step: None, key: None, hooks: None,
    };
    p.ctx.index.with(|s| s.taken.insert("пара".into(), found));
    let all = [(MARS, "MARSCOIN".to_string()), (SPCXB, "SPCXB".to_string())].into();
    // Первый найденный вид пула остаётся (pools/market.rs, seen).
    let first = market_mids::find(&p.ctx, &all, mids).0.into_iter().next().expect("пара найдена");
    let other = if first.coin == MARS { SPCXB } else { MARS };
    (first.coin, other)
}

/// Сцена. `spcxb_first` — порядок списка промежуточных: да — SPCXB раньше MARSCOIN, как в сорванных сделках: пара ложится как (монета
/// MARSCOIN, встречный SPCXB); нет — наоборот.
pub async fn scene(spcxb_first: bool) -> Parts {
    let (got, rec) = (route_common::load(DIR), json_of("pools"));
    let p = Parts::new(route_common::ctx().await);
    p.tokens.set(&[asset("USDT", USDT), asset("MARSCOIN", MARS), asset("SPCXB", SPCXB)]);
    for (t, d) in rec["decimals"].as_object().unwrap() {
        p.tokens.remember_decimals(t.parse().unwrap(), d.as_u64().unwrap() as u8);
    }
    for id in ["pancakeswap_v2", "pancakeswap_v3"] {
        for (k, v) in [("dex.universal_router", "0xd9c500dff816a1da21a48a732d3498bf09dc9aeb"), ("dex.permit2", "0x31c2f6fcff4f8759b3bd5bf0e1084a055615c768")] {
            p.ctx.settings.set(k, Scope::Dex(id.into()), Some(json!(v)), "тест").await.unwrap();
        }
    }
    for (k, v) in [
        ("dex.deadline_s", json!(300)), ("dex.approve_unlimited", json!(true)), ("dex.permit2_expiration_s", json!(3600)),
        ("exec.dex_slippage_pct", json!("0.5")), ("smart.universal_router", json!("0xd9c500dff816a1da21a48a732d3498bf09dc9aeb")),
        ("smart.permit2", json!("0x31c2f6fcff4f8759b3bd5bf0e1084a055615c768")),
    ] {
        set(&p, k, v).await;
    }
    // Исполнитель у кошелька: сплит через два роутера идёт одной его транзакцией, как у бота.
    route_common::executor(&p, rec["executor"].as_str().unwrap()).await;
    let mid = |address, ticker: &str| Mid { address, ticker: ticker.into() };
    let (s, m) = (mid(SPCXB, "SPCXB"), mid(MARS, "MARSCOIN"));
    let list = if spcxb_first { vec![s, m] } else { vec![m, s] };
    let (coin, counter) = sides_of_pair(&p, &list);
    assert_eq!(coin == MARS, spcxb_first, "вид записи пары — от порядка списка");
    p.mids.set(list);
    for (t, a) in [("MARSCOIN", MARS), ("SPCXB", SPCXB)] {
        check(&p, t, a, CheckState::Known(zero()));
    }
    let v3 = |key: &str, pancake: bool, coin: Address| {
        let x = &rec["pools"][key];
        let n = |k: &str| x[k].as_i64().unwrap();
        let words = (x["words"][0].as_i64().unwrap() as i16, x["words"][1].as_i64().unwrap() as i16);
        let at = x["pool_id"].as_str().unwrap().parse().unwrap();
        route_common::v3(&got, x["tag"].as_str().unwrap(), pancake, n("spacing") as i32, n("fee") as u32, words, at, coin, USDT)
    };
    let PoolRef::Contract(pair) = PAIR else { panic!("адрес пары") };
    let v2 = route_common::v2(&got, "MARS-SPCXB v2", pair, coin, counter);
    // Налог записи — по токену входа: MARSCOIN → SPCXB и SPCXB → MARSCOIN; сторона пула — от вида записи.
    let (into_spcxb, into_mars) = (dec(&rec["taxes"]["sell"]["pct"]), dec(&rec["taxes"]["buy"]["pct"]));
    let pair_taxes = if coin == MARS { pool_taxes(into_mars, into_spcxb) } else { pool_taxes(into_spcxb, into_mars) };
    for (mut e, taxes) in [
        (v3("pcs", true, MARS), route_common::clean_taxes()),
        (v3("uni", false, MARS), route_common::clean_taxes()),
        (v3("back", false, SPCXB), route_common::clean_taxes()),
        (v2, pair_taxes),
    ] {
        e.ticker = if e.coin == MARS { "MARSCOIN".into() } else { "SPCXB".into() };
        let r = e.pool.reference.clone();
        p.registry.put(e);
        facts(&p, &r, taxes);
    }
    p
}

/// Сделка записи по имени.
pub fn cell(name: &str) -> Value {
    json_of("cells").as_array().unwrap().iter().find(|c| c["name"] == name).unwrap_or_else(|| panic!("нет сделки «{name}»")).clone()
}

pub fn pool_ref(v: &Value) -> PoolRef {
    PoolRef::Contract(v.as_str().unwrap().parse().unwrap())
}

/// Маршрут сделки записи: доли и пулы — ровно записанные (другой маршрут подставить нечем).
pub fn route(p: &Parts, c: &Value) -> DexRoute {
    let legs = c["legs"].as_array().unwrap();
    let total: Decimal = legs.iter().map(|l| coins(&l["amount_in"])).sum();
    let legs = legs.iter().map(|l| RouteLeg {
        share: coins(&l["amount_in"]) / total,
        hops: l["pools"].as_array().unwrap().iter().map(|r| {
            let e = p.registry.get(&pool_ref(r)).unwrap();
            RouteHop { family: e.family.id.into(), kind: e.pool.kind, pool: e.pool.reference, fee_mode: None }
        }).collect(),
        expected_out: coins(l["expected"].as_array().unwrap().last().unwrap()),
    }).collect();
    DexRoute { mode: RouteMode::Graph, legs, block: 1, gas_units: 0, executable: true, exec_note: None }
}

/// Сделка записи живой сборкой: (пути долей с количеством, шаги с минимумами). Ошибки — как у сборки бота.
pub async fn built(p: &Parts, c: &Value) -> GatewayResult<(Vec<(Path, Decimal)>, Vec<Vec<Step>>)> {
    let side = if c["side"] == "buy" { Side::Buy } else { Side::Sell };
    let coin: Address = c[if side == Side::Buy { "token_out" } else { "token_in" }].as_str().unwrap().parse().unwrap();
    let legs = c["legs"].as_array().unwrap();
    let qty = legs.iter().map(|l| if side == Side::Buy { coins(l["expected"].as_array().unwrap().last().unwrap()) } else { coins(&l["amount_in"]) }).sum();
    let (q, taxes) = (p.quoting(), zero());
    let v = Via { q: &q, coin, usdt: USDT, side, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
    let route = route(p, c);
    // Худшая цена не связывает: минимум сделки — от допуска проскальзывания, как в записи.
    let worst_price = if side == Side::Buy { Decimal::from(1_000_000) } else { Decimal::new(1, 6) };
    let req = TradeRequest {
        venue: VenueId("bsc_dex".into()), asset: asset("ТЕСТ", coin), side, qty, worst_price, deal_id: "тест-750".into(),
        route: Some(route.clone()), exit_position: false, remeasure: None,
    };
    let paths = dry_paths::live_paths(&v, &req, &route, false).await?;
    let mut steps = Vec::new();
    for (path, qty) in &paths {
        steps.push(chain::steps(&p.ctx, &req, path, *qty, (18, 18))?);
    }
    leg_min::set_leg_mins(&p.ctx, &req, paths.iter().map(|(x, q)| (x, *q)), &mut steps, None, (18, 18))?;
    Ok((paths, steps))
}
