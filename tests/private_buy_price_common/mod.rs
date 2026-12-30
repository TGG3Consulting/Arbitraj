//! Файл: tests/private_buy_price_common/mod.rs
//! Что делает: общее тестов минимума и чаевых покупки решения 627: запись покупки BELDEX (tests/buy_bound_common) проходит
//! рабочий путь — выбор пути (closed/path.rs trade), минимумы долей (exec/leg_min.rs), отправка (submit) — на сцене
//! tests/private_buy_common. Форма доли — запись CAKE 29.10.2026 (tests/route_common), как в tests/buy_bound_legs_591.rs.
//! Кто вызывает: tests/private_buy_{price, tip}_627.rs. От чего зависит: arb::venues::bsc_dex::{closed, exec, quote}.
//! Настройки: числа сцены.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::{Address, U256, hex};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{PoolRef, Side, TokenTaxes, TradeRequest, VenueId};
use arb::gateway::buy_bound::{self, Model};
use arb::gateway::errors::GatewayResult;
use arb::gateway::tip_budget::{self, Gross, ProfitBudget};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::path;
use arb::venues::bsc_dex::exec::chain::{self, Step};
use arb::venues::bsc_dex::exec::leg_min::set_leg_mins;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::path::Path;
use arb::venues::bsc_dex::quote::route_calc::Leg;
use arb::venues::bsc_dex::quote::{graph_legs, graph_seq, select};
use arb::venues::bsc_dex::wallet::nonce::Nonces;

use crate::buy_bound_common::{bounded, d, mark, req};
use crate::private_buy_common::{Wire, posts_until, raw_of, set};
use crate::route_common::{self, USDT, WBNB, WBNB_USDT_V2};

pub const DECS: (u8, u8) = (9, 18);
/// Чистая прибыль плана записи BELDEX.
pub const PROFIT: &str = "0.8783349245608470903889956755";

/// Что получилось у одной сборки.
#[derive(Debug, Clone, PartialEq)]
pub struct Built {
    /// Минимумы долей, единицы монеты.
    pub min: Vec<U256>,
    /// Минимум промежуточного шага первой доли.
    pub mid: U256,
    pub worst: Decimal,
    pub marked: bool,
}

impl Built {
    /// Сумма минимумов, монет.
    pub fn coins(&self) -> Decimal {
        num::to_decimal(self.min.iter().fold(U256::ZERO, |a, x| a + *x), DECS.0).unwrap()
    }
}

pub async fn venue(env: &Env, name: &str, v: Value) {
    set(&env.ctx, name, Scope::Venue(env.ctx.place.id.into()), v).await;
}

/// Окружение пулов записи CAKE с допуском цены 0,5 %.
pub async fn pools() -> Parts {
    let p = route_common::parts().await;
    for (n, v) in [("exec.dex_slippage_pct", json!("0.5")), ("dex.deadline_s", json!(60))] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    p
}

/// Доли покупки: монеты и вход плана поделены по весам, последняя — остаток.
fn shares(p: &Parts, m: &Model, weights: &[u32], paid: Decimal) -> Vec<(Path, Decimal)> {
    let q = p.quoting();
    let e = q.reg.get(&PoolRef::Contract(WBNB_USDT_V2)).unwrap();
    let side = graph_legs::hop_side(&e, USDT).unwrap();
    let usable = select::usable(&q, &e, side, 18).unwrap();
    let leg = Leg { usable, entry: e, token_in: USDT, token_out: WBNB, dec_in: 18, dec_out: 18 };
    let free = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    let one = [(std::slice::from_ref(&leg), Decimal::ONE)];
    let form = graph_seq::eval(&q.ctx, &one, Side::Buy, &free).unwrap().remove(0);
    let total = Decimal::from(weights.iter().sum::<u32>());
    let (mut coins_left, mut paid_left, mut out) = (m.qty, paid, Vec::new());
    for (i, w) in weights.iter().enumerate() {
        let last = i + 1 == weights.len();
        let part = |all: Decimal, left: Decimal| if last { left } else { (all * Decimal::from(*w) / total).round_dp(9) };
        let (coins, usdt) = (part(m.qty, coins_left), part(paid, paid_left));
        (coins_left, paid_left) = (coins_left - coins, paid_left - usdt);
        out.push((Path { hops: form.hops.clone(), coins, usdt }, coins));
    }
    out
}

/// Шаги долей с минимумами; первая доля — из двух шагов: минимум первого — ожидаемое × (1 − допуск), как в exec/chain.rs.
pub fn build(env: &Env, p: &Parts, r: &TradeRequest, m: &Model, weights: &[u32]) -> Built {
    let paths = shares(p, m, weights, (m.qty * m.avg).round_dp(18));
    let steps = |x: &(Path, Decimal)| chain::steps(&p.ctx, r, &x.0, x.1, DECS).unwrap();
    let mut legs: Vec<Vec<Step>> = paths.iter().map(steps).collect();
    let mut first = steps(&paths[0]);
    first[0].order.min_out = mid_before(paths[0].1);
    legs[0].splice(0..0, first);
    set_leg_mins(&env.ctx, r, paths.iter().map(|(x, q)| (x, *q)), &mut legs, None, DECS).unwrap();
    Built {
        min: legs.iter().map(|l| l.last().unwrap().order.min_out).collect(),
        mid: legs[0][0].order.min_out,
        worst: r.worst_price.get(),
        marked: buy_bound::of(r).is_some(),
    }
}

/// Прежний минимум промежуточного шага.
pub fn mid_before(coins: Decimal) -> U256 {
    num::to_units(coins * d("0.995"), DECS.0).unwrap()
}

/// Бюджет ядра этой покупки. `native` — цена монеты газа.
pub fn budget(m: &Model, native: Option<&str>) -> ProfitBudget {
    ProfitBudget {
        profit_usdt: d(PROFIT),
        min_usdt: m.min_usd,
        planned_gross: Some(Gross::Buy { cost: m.qty * m.avg, min_pct: m.min_pct }),
        native_usdt: native.map(d),
        rate_capacity_usdt: None,
        expires: Instant::now() + Duration::from_secs(60),
    }
}

/// Запрос покупки BELDEX этой площадки.
pub fn order(env: &Env, m: &Model) -> TradeRequest {
    TradeRequest { venue: VenueId(env.ctx.place.id.into()), ..req(Side::Buy, m) }
}

/// Сборка покупки рабочим путём с признаком 591, без отправки.
pub async fn built(env: &Env, p: &Parts, weights: &[u32], native: Option<&str>) -> GatewayResult<Built> {
    let m = bounded();
    let run = |r: TradeRequest| async move { Ok(build(env, p, &r, &m, weights)) };
    let trade = buy_bound::scope(mark(&m), path::trade(&env.ctx, order(env, &m), run));
    tip_budget::scope(Some(budget(&m, native)), trade).await
}

/// То же и отправка. Возвращает: сборку и подписанную транзакцию из первой отправки (их `n`).
pub async fn sent(env: &Env, w: &Wire, p: &Parts, native: Option<&str>, n: usize) -> GatewayResult<(Built, TxEnvelope)> {
    let (m, nonces, parse) = (bounded(), Nonces::default(), Default::default());
    let slot = nonces.acquire(&env.ctx).await?;
    let run = |r: TradeRequest| async move {
        let b = build(env, p, &r, &m, &[1]);
        let call = (Address::repeat_byte(0x42), vec![0xde, 0xad].into(), U256::ZERO);
        path::submit(env, &slot, call, None, None, (&r, &parse)).await.map(|_| b)
    };
    let trade = buy_bound::scope(mark(&m), path::trade(&env.ctx, order(env, &m), run));
    let b = tip_budget::scope(Some(budget(&m, native)), trade).await?;
    let all = posts_until(w, n).await;
    assert_eq!(all.len(), n, "{all:?}");
    let raw = hex::decode(raw_of(&all[0].1)).unwrap();
    Ok((b, TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap()))
}

/// Чаевые за газ и лимит газа транзакции.
pub fn tip_of(tx: &TxEnvelope) -> (u128, u64) {
    (tx.max_priority_fee_per_gas().unwrap(), tx.gas_limit())
}
