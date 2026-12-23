//! Файл: tests/cycle_common/mod.rs
//! Что делает: циклы DEX ↔ DEX на записанных пулах для проверки подбора входа (решения 599–602): покупка CAKE в пулах
//! записи routes_2026-10-30, продажа — в пулах записи routes_2026-10-29 (дрейф цены между блоками даёт прибыль), и цикл
//! с пулом CAKE/USDT V2 записи 24.10.2026 (tests/size_common). Выход считает адаптер (quote/cycle.rs eval), точку —
//! ядро (cycle_curve.rs point). Параметры СЦЕНАРИЯ (в записях их нет, задаёт тест): делитель ликвидности, затраты
//! цикла, комиссия займа, бюджет.
//! Кто вызывает: tests/core_cycle_*.rs, core_size_early_steps_600.rs, core_size_same_601.rs.
//! От чего зависит: tests/route_common, tests/size_common, arb::core::{cycle_curve, size}, arb::venues::bsc_dex::quote.
#![allow(dead_code)]

use std::sync::Arc;

use alloy_primitives::{Address, U256};
use arb::core::cycle_curve::point;
use arb::core::size::{Curve, Fail, Params, Point};
use arb::core::types::{CycleQuote, PoolRef, PoolState};
use arb::gateway::errors::ErrorCode;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::num::{to_decimal, to_units};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::flash_book::Fee;
use arb::venues::bsc_dex::quote::route_calc::Leg;
use arb::venues::bsc_dex::quote::select::Usable;
use arb::venues::bsc_dex::quote::{cycle, cycle_proof};
use rust_decimal::Decimal;

use crate::route_common::{
    self, CAKE, CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS, USDT, WBNB, WBNB_USDT_V2,
};
use crate::size_common;

/// Пулы двух записей (29.10 и 30.10) и пул V2 записи 24.10 с адресами монет записи маршрута.
pub struct Scene {
    old: Parts,
    new: Parts,
    v2: Entry,
}

/// Пул записи по адресу.
fn entry(p: &Parts, a: Address) -> Entry {
    p.registry.get(&PoolRef::Contract(a)).expect("пул записи")
}

impl Scene {
    pub async fn load() -> Self {
        let old = route_common::parts_from("tests/data/routes_2026-10-29").await;
        let new = route_common::parts_from("tests/data/routes_2026-10-30").await;
        let rec = size_common::Rec::load("cycle-common").await;
        let mut v2 = entry(&old, WBNB_USDT_V2);
        (v2.pool.token0, v2.pool.token1, v2.coin, v2.usdt) = (CAKE, USDT, CAKE, USDT);
        v2.pool.state = rec.pool.pool.state.clone();
        v2.pool.reference = PoolRef::Contract(size_common::PAIR);
        Self { old, new, v2 }
    }

    pub fn ctx(&self) -> &Ctx {
        &self.old.ctx
    }

    /// Циклы от USDT: имя и ноги; ликвидность каждого пула делится на `k` (сценарий; 1 — запись как есть).
    pub fn cycles(&self, k: u128) -> Vec<(&'static str, Vec<Leg>)> {
        let (o, n) = (&self.old, &self.new);
        let leg = |e: Entry, a: Address, b: Address| leg(scaled(e, k), a, b);
        let buy = || leg(entry(n, CAKE_USDT_PCS), USDT, CAKE);
        let sell = || leg(entry(o, CAKE_USDT_PCS), CAKE, USDT);
        let uni = leg(entry(n, CAKE_USDT_UNI), USDT, CAKE);
        let v2 = leg(self.v2.clone(), CAKE, USDT);
        let from_v2 = vec![
            leg(entry(n, WBNB_USDT_V2), USDT, WBNB),
            leg(entry(n, CAKE_WBNB_PCS), WBNB, CAKE),
            leg(entry(o, CAKE_USDT_UNI), CAKE, USDT),
        ];
        let to_v2 = vec![
            buy(),
            leg(entry(o, CAKE_WBNB_PCS), CAKE, WBNB),
            leg(entry(o, WBNB_USDT_V2), WBNB, USDT),
        ];
        vec![
            ("V3 → V3", vec![buy(), sell()]),
            ("V3 uni → V3 pcs", vec![uni, sell()]),
            ("V2 → V3 → V3 через WBNB", from_v2),
            ("V3 → V3 → V2 через WBNB", to_v2),
            ("V3 → V2 (запись 24.10)", vec![buy(), v2]),
        ]
    }
}

/// Пул с ликвидностью, делённой на k (сценарий): V2 — резервы, V3 — ликвидность и тики.
fn scaled(mut e: Entry, k: u128) -> Entry {
    match &mut e.pool.state {
        PoolState::V2 { reserve0, reserve1 } => {
            *reserve0 /= U256::from(k);
            *reserve1 /= U256::from(k);
        }
        PoolState::V3 { liquidity, .. } => *liquidity /= k,
        s => panic!("вид пула записи: {s:?}"),
    }
    if let Some(m) = &mut e.ticks {
        for t in Arc::make_mut(&mut m.ticks).values_mut() {
            t.gross /= k;
            t.net /= k as i128;
        }
    }
    e
}

/// Нога с явным допуском (как tests/bsc_dex_bound_cycles_t171.rs): без крючка и налога, decimals записи 18.
fn leg(entry: Entry, token_in: Address, token_out: Address) -> Leg {
    Leg {
        entry,
        usable: Usable {
            one_share_only: false,
            gas: 0,
            hook_pct: Decimal::ZERO,
            tax_pct: Decimal::ZERO,
            hook: Default::default(),
        },
        token_in,
        token_out,
        dec_in: 18,
        dec_out: 18,
    }
}

/// Кривая цикла на записи: затраты цикла и комиссия займа — параметры сценария. `loan_in_goal` = нет — цель подбора до
/// решения 599 (прибыль без комиссии займа).
pub struct RecCycle<'a> {
    pub ctx: &'a Ctx,
    pub legs: &'a [Leg],
    pub cost: Decimal,
    pub fee: Fee,
    pub loan_in_goal: bool,
    pub evals: u32,
}

#[async_trait::async_trait]
impl Curve for RecCycle<'_> {
    type Data = CycleQuote;

    async fn at(&mut self, qty: Decimal) -> Result<Point<CycleQuote>, Fail> {
        self.evals += 1;
        let path = cycle::eval(self.ctx, self.legs, qty).map_err(|e| match e.code {
            ErrorCode::NoRoute => Fail::TooLarge(e.message),
            _ => Fail::Stop(e.message),
        })?;
        // Режим кошелька — ровно Decimal::ZERO, как у адаптера (quote/cycle_cost.rs).
        let fee = match self.fee {
            Fee::Zero => Decimal::ZERO,
            f => to_decimal(f.of(to_units(qty, 18).unwrap()), 18).unwrap(),
        };
        let c = CycleQuote {
            input: path.coins,
            output: path.usdt,
            cost_bnb: Decimal::ZERO,
            cost_base: self.cost,
            net_base: path.usdt - path.coins - self.cost,
            base_usdt: Decimal::ONE,
            bnb_usdt: Decimal::ONE,
            wallet_base: None,
            form: "запись".into(),
            loan_fee_base: fee,
            loan_cap: None,
            loan_limits: vec![],
            proof: cycle_proof::build(self.ctx, self.legs),
        };
        let mut p = point(qty, c);
        if !self.loan_in_goal {
            p.profit = p.data.net_base * p.data.base_usdt;
        }
        Ok(p)
    }
}

/// Параметры подбора: шаг 0,1 базовой, сетка 12 (как модели t159), бюджет — сценарий.
pub fn params(budget: Decimal) -> Params {
    Params {
        step: Decimal::new(1, 1),
        budget,
        guess: budget,
        buy_breaks: vec![],
        sell_breaks: vec![],
        bisect_steps: 40,
        grid_points: 12,
        refine_steps: 60,
        tolerance_pct: Decimal::new(1, 2),
        max_evals: 1000,
        par_points: 1,
        bisect_probes: 1,
        early_floor: None,
        reuse: false,
        par_blocked: false,
        ext: Default::default(),
    }
}
