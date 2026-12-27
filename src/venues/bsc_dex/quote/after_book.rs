//! Файл: venues/bsc_dex/quote/after_book.rs
//! Что делает: решение 594 — обмен в пуле ПОСЛЕ прошлых обменов того же расчёта (свои идущие продажи других монет,
//! quote/after.rs). S(x) — выход пула на вход x после крючка по памяти. Как считается:
//! - вид из quote/pool_after.rs appliable (V2 и родственные, V3, часть Vault) — настоящее состояние после прошлых
//!   обменов, как в контракте;
//! - прочие — разность S(p + x) − S(p), p — вход прошлых обменов в ту же сторону. V4 / Infinity CL без крючка и
//!   Solidly с выводимой комиссией — равенство до округления; Curve-стейбл с комиссией в резерве выхода — ниже
//!   настоящего (записи tests/data/two_swaps_2026-12-23);
//! - комиссия остаётся в кривой (Uniswap V1, Bancor, пулы хранилища Balancer) — S(p′ + x) − S(p′), p′ = p / (1 − f), f —
//!   комиссия пула (quote/steps.rs fee_for_input): не выше настоящего;
//! - LB / Bin, Algebra, лесенки цен и влияние крючка — та же разность, ОЦЕНКА без доказательства: вызывающий берёт
//!   k ≤ 1, цена не лучше сегодняшней.
//!
//! Прошлый обмен в обратную сторону не учитывается: цену он только улучшил бы. Разные пары одного многомонетного пула:
//! общий вход — p в той же монете, общий выход — p по точному выходу нашей пары.
//! Чужой обмен, не исполнимый в пуле, остаётся в p целиком: наш после него тоже не исполним (NoRoute).
//! Кто вызывает: quote/after.rs.
//! От чего зависит: quote/after_pool.rs (S, крючок, ключ, тексты), quote/pool_after.rs, quote/exact_out_fit.rs,
//! quote/steps.rs, pools/registry.rs, num.rs, gateway/quote_ahead.rs.
//! Настройки: через вызываемые — dex.v2_fee_pct [вид пула V2], dex.exact_out_fit_max_iters [площадка DEX].

use std::collections::HashMap;
use std::sync::Arc;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{PoolRef, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::quote_ahead::SHORT;

use super::super::ctx::Ctx;
use super::super::num;
use super::super::pools::registry::Entry;
use super::after_pool::{after_hook, fee_stays, key, moved, out, short};
pub use super::after_pool::{Pair, Step};
use super::{exact_out_fit, pool_after, steps};

/// Прошлый обмен: ключ состояния, в которое он уже внесён (None — не внесён), направление, вход и выход.
struct Past {
    applied: Option<PoolRef>,
    token_in: Address,
    token_out: Address,
    paid: U256,
    got: U256,
}

/// Пулы после прошлых обменов расчёта.
#[derive(Default)]
pub struct Book {
    states: HashMap<PoolRef, PoolState>,
    past: HashMap<PoolRef, Vec<Past>>,
}

impl Book {
    /// Был ли в пуле пары обмен, который её сдвигает. Ошибок нет.
    pub fn touches(&self, p: &Pair) -> bool {
        self.past
            .get(&p.0)
            .is_some_and(|v| v.iter().any(|x| x.token_in == p.1 || x.token_out == p.2))
    }

    /// Что делает: чужой обмен; против нашего направления — не записывается (шапка). Принимает: окружение, обмен, вход,
    /// наши пары. Возвращает: выход; не исполним — 0, вход остаётся в p. Ошибок нет.
    pub fn foreign(&mut self, ctx: &Ctx, s: &Step, x: U256, ours: &[Pair]) -> U256 {
        let (site, from, to) = s.pair();
        let back = ours.iter().any(|(r, i, o)| {
            *r == site && (from == *o || to == *i) && from != *i && to != *o
        });
        match self.fill(ctx, s, x) {
            Ok((got, _)) if back => got,
            Ok((got, st)) => {
                self.record(s, x, got, st);
                got
            }
            Err(_) => {
                if !back {
                    self.record(s, x, U256::ZERO, None);
                }
                U256::ZERO
            }
        }
    }

    /// Что делает: наш обмен после прошлых. Принимает: окружение, обмен, вход. Возвращает: выход после крючка.
    /// Ошибки: NoRoute — не исполним целиком.
    pub fn ours(&mut self, ctx: &Ctx, s: &Step, x: U256) -> GatewayResult<U256> {
        let (got, st) = self.fill(ctx, s, x)?;
        self.record(s, x, got, st);
        Ok(got)
    }

    /// Запомнить обмен: новое состояние пула или вход в p. Ошибок нет.
    fn record(&mut self, s: &Step, paid: U256, got: U256, st: Option<PoolState>) {
        let applied = st.map(|st| {
            let k = key(&s.entry);
            self.states.insert(k.clone(), st);
            k
        });
        self.past.entry(s.entry.liquidity_site()).or_default().push(Past {
            applied,
            token_in: s.token_in,
            token_out: s.token_out,
            paid,
            got,
        });
    }

    /// Обмен на пуле после прошлых: выход после крючка и новое состояние (у вида из appliable). Ошибки: NoRoute.
    fn fill(&self, ctx: &Ctx, s: &Step, x: U256) -> GatewayResult<(U256, Option<PoolState>)> {
        let cur = self.states.get(&key(&s.entry)).map_or_else(
            || Arc::clone(&s.entry),
            |st| Arc::new(moved(&s.entry, st)),
        );
        let next = if pool_after::appliable(&cur) {
            Some(pool_after::apply(ctx, &cur, s.token_in, x).map_err(|e| short(ctx, &cur, &e.message))?)
        } else {
            None
        };
        let p = self.before(ctx, s, &cur)?;
        if p.is_zero() {
            return match next {
                Some((r, st)) => Ok((after_hook(ctx, s, x, r.amount_out)?, Some(st))),
                None => Ok((out(ctx, s, &cur, x)?, None)),
            };
        }
        let sum = p
            .checked_add(x)
            .ok_or_else(|| ctx.err(ErrorCode::NoRoute, SHORT))?;
        let got = out(ctx, s, &cur, sum)?.saturating_sub(out(ctx, s, &cur, p)?);
        Ok((got, next.map(|(_, st)| st)))
    }

    /// p нашей пары — вход прошлых обменов пула, не внесённых в его состояние (у видов с комиссией в кривой — p′).
    /// Ошибки: NoRoute (комиссия пула не известна).
    fn before(&self, ctx: &Ctx, s: &Step, cur: &Entry) -> GatewayResult<U256> {
        let Some(past) = self.past.get(&s.entry.liquidity_site()) else {
            return Ok(U256::ZERO);
        };
        let k = key(&s.entry);
        let mut p = U256::ZERO;
        for x in past.iter().filter(|x| x.applied.as_ref() != Some(&k)) {
            let more = if x.token_in == s.token_in {
                x.paid
            } else if x.token_out == s.token_out {
                // Решение 700: пул без обратной формулы — подбор входа (exact_out_fit.rs), раньше прошлая сделка считалась нулём.
                // Нуль остаётся, только когда подбор выключен или его предела не хватило.
                exact_out_fit::swap_out(ctx, cur, s.token_in, x.got).map_or(U256::ZERO, |r| r.amount_in)
            } else {
                U256::ZERO
            };
            p = p.saturating_add(more);
        }
        if p.is_zero() || !fee_stays(cur) {
            return Ok(p);
        }
        // p / (1 − f), доля f — с точностью 10^−12.
        let one = Decimal::from(1_000_000_000_000u64);
        let f = steps::fee_for_input(ctx, cur, s.token_in, p)? / Decimal::ONE_HUNDRED;
        let rest = num::to_units((Decimal::ONE - f) * one, 0).filter(|r| !r.is_zero());
        let rest = rest.ok_or_else(|| ctx.err(ErrorCode::NoRoute, SHORT))?;
        Ok(p.saturating_mul(U256::from(1_000_000_000_000u64)) / rest)
    }
}
