//! Файл: venues/bsc_dex/pools/llamma_order.rs
//! Что делает: решение 581 (Б1) — состояние формулы LLAMMA перед сделкой без новых запросов: попутчиком лесенки
//! get_dxdy едут геттеры AMM (вместо слотов хранилища, которых в multicall нет) и полосы:
//! - с покупкой — price_oracle, get_base_price, fee, active / min / max_band, price_oracle_contract, price() оракула,
//!   dynamic_fee и полосы окна фона, ближние к active_band — первыми;
//! - с продажей — полосы нового окна, если active_band сдвинулась или хвост не влез.
//!
//! Из фона — неизменяемые кода (тот же keccak кода AMM) и адрес оракула (сверяется price_oracle_contract()). Доля
//! динамической комиссии — dynamic_fee() (уже max(fee, доля)); у V2 этого геттера нет — limit_p_o по old_p_o фона, принята,
//! только если её цена = price_oracle(). Полосы окна не хватило — формула кончается перед ней (State.proven), дальше хорда.
//! Кто вызывает: pools/llamma_quotes.rs (load).
//! От чего зависит: pools/{llamma_formula, order_read}.rs, math/{llamma_v1, ladder_proof}.rs, quote/side_fit.rs.
//! Настройки: dex.load_batch (через Rider), dex.quoter_max_diff_pct (порог годной точки), dex.multicall3.

use std::collections::BTreeMap;
use std::sync::Arc;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U256};

use crate::core::types::PoolState;
use crate::core::types::llamma::{Formula, Ready, State};

use super::super::ctx::Ctx;
use super::super::math::ladder_proof::{Got, prefix};
use super::super::math::llamma_v1::{around, limit_p_o};
use super::super::node::call;
use super::balancer_v1::data;
use super::llamma_formula::{ILlammaV1 as I, int, proof_out, proof_points};
use super::order_read::{Ask, Rider};
use super::registry::Entry;

/// Геттеров перед полосами.
const HEAD: usize = 9;
const CUT: &str = "геттеры AMM не влезли в пачку лесенки (dex.load_batch) или откатились";

/// Попутчик лесенки и номера полос его вызовов, по порядку.
#[derive(Default)]
pub(super) struct Bands {
    pub rider: Rider,
    asked: Vec<i64>,
}

/// Состояние фоновой записи с формулой (runtime задан — того же кода AMM). Ошибок нет.
fn formula(bg: &Entry, runtime: Option<B256>) -> Option<(&State, &Formula)> {
    match &bg.pool.state {
        PoolState::Llamma(s) if runtime.is_none_or(|r| s.runtime == r) => Some((s, s.formula.as_deref()?)),
        _ => None,
    }
}

/// Геттеры AMM и цена оракула `oracle`, HEAD вызовов.
fn head(amm: Address, oracle: Address) -> [Ask; HEAD] {
    [
        data(amm, I::price_oracleCall {}),
        data(amm, I::get_base_priceCall {}),
        data(amm, I::feeCall {}),
        data(amm, I::active_bandCall {}),
        data(amm, I::min_bandCall {}),
        data(amm, I::max_bandCall {}),
        data(amm, I::price_oracle_contractCall {}),
        data(oracle, I::priceCall {}),
        data(amm, I::dynamic_feeCall {}),
    ]
}

/// Ответ геттера; None — не влез, откатился или не по ABI. Ошибок нет.
fn get<C: SolCall>(r: &Rider, i: usize) -> Option<C::Return> {
    let raw: &Bytes = r.rows().get(i)?.as_ref().ok()?;
    call::decode::<C>(raw).ok()
}

impl Bands {
    /// Чтения по фоновому состоянию; пусто — формулы в фоне нет. Ошибок нет.
    pub fn ask(amm: Address, runtime: B256, bg: Option<&Entry>) -> Self {
        let mut b = Self::default();
        if let Some((_, f)) = bg.and_then(|e| formula(e, Some(runtime))) {
            b.rider.push(head(amm, f.oracle));
            b.push(amm, f.bands_at);
        }
        b
    }
    /// Полосы окна [active, min, max], которых в очереди ещё нет, ближние к active — первыми. Ошибок нет.
    fn push(&mut self, amm: Address, at: [i64; 3]) {
        let Some((lo, hi)) = around(at) else {
            return;
        };
        let mut new: Vec<i64> = (lo..=hi).filter(|n| !self.asked.contains(n)).collect();
        new.sort_by_key(|n| (n - at[0]).abs());
        for n in &new {
            let pair = [data(amm, I::bands_xCall { n: int(*n) }), data(amm, I::bands_yCall { n: int(*n) })];
            self.rider.push(pair);
        }
        self.asked.extend(new);
    }
    /// Свежие [active, min, max]. None — не прочитаны. Ошибок нет.
    fn at(&self) -> Option<[i64; 3]> {
        let n = |v: alloy_primitives::I256| i64::try_from(v).ok();
        let r = &self.rider;
        Some([n(get::<I::active_bandCall>(r, 3)?)?, n(get::<I::min_bandCall>(r, 4)?)?, n(get::<I::max_bandCall>(r, 5)?)?])
    }
    /// Дозапрос полос нового окна. Ошибок нет.
    pub fn more(&mut self, amm: Address) {
        if let Some(at) = self.at() {
            self.push(amm, at);
        }
    }
    /// Формула из ответов и признак «окно полос прочитано целиком». Ошибка — причина, почему формулы нет.
    fn filled(&self, was: &Formula, timestamp: u64) -> Result<(Formula, bool), &'static str> {
        let r = &self.rider;
        let at = self.at().ok_or(CUT)?;
        let p_o = get::<I::price_oracleCall>(r, 0).ok_or(CUT)?;
        let base_price = get::<I::get_base_priceCall>(r, 1).ok_or(CUT)?;
        let fee = get::<I::feeCall>(r, 2).ok_or(CUT)?;
        if get::<I::price_oracle_contractCall>(r, 6).ok_or(CUT)? != was.oracle {
            return Err("сменился контракт оракула — фон его ещё не прочитал");
        }
        let price = get::<I::priceCall>(r, 7).ok_or(CUT)?;
        let known: BTreeMap<i64, [U256; 2]> = (0..self.asked.len())
            .filter_map(|k| {
                let xy = [get::<I::bands_xCall>(r, HEAD + 2 * k)?, get::<I::bands_yCall>(r, HEAD + 2 * k + 1)?];
                Some((self.asked[k], xy))
            })
            .collect();
        let window = around(at).ok_or("active_band вне [min_band, max_band]")?;
        if !known.contains_key(&at[0]) {
            return Err("полоса active_band не прочитана");
        }
        let edge = |step: i64, end: i64| {
            let mut n = at[0];
            while n != end && known.contains_key(&(n + step)) {
                n += step;
            }
            n
        };
        let (lo, hi) = (edge(-1, window.0), edge(1, window.1));
        let mut f = Formula {
            timestamp,
            price,
            fee,
            bands_at: at,
            first_band: lo,
            bands: known.range(lo..=hi).map(|(_, b)| *b).collect(),
            ready: None,
            ..was.clone()
        };
        let share = match get::<I::dynamic_feeCall>(r, 8) {
            Some(v) => v,
            None => {
                let [p, share] = limit_p_o(&f).ok_or("предел цены оракула не посчитан")?;
                (p == p_o).then_some(share).ok_or("обмен в AMM после фонового чтения сменил old_p_o")?
            }
        };
        f.ready = Some(Ready { p_o: [p_o, share], base_price });
        Ok((f, (lo, hi) == window))
    }
    /// Состояние перед сделкой: с формулой, если она собралась; потеря — в журнал (order_read::lost). Ошибок нет.
    pub fn attach(&self, c: &Ctx, bg: Option<&Entry>, timestamp: u64, mut s: State) -> State {
        let Some((e, (was, f))) = bg.and_then(|e| Some((e, formula(e, None)?))) else {
            return s;
        };
        let why = match self.filled(f, timestamp) {
            _ if was.runtime != s.runtime => "сменился код AMM",
            Ok((f, full)) => {
                if let Ok(min_out) = super::super::quote::side_fit::min_units(c) {
                    s.proven = proven(&s, &f, full, min_out);
                    s.exact = s.proven.map(|n| n > 0);
                }
                s.formula = Some(Arc::new(f));
                "формула не совпала с точками лесенки или полос окна не хватило на две точки"
            }
            Err(why) => why,
        };
        super::order_read::lost(e.family.id, &e.pool.reference, was.exact, s.exact, why);
        s
    }
}

/// Сколько первых точек каждой стороны доказано; full — окно полос прочитано целиком, иначе ответ None — нехватка полосы.
pub fn proven(s: &State, f: &Formula, full: bool, min_out: U256) -> [usize; 2] {
    [0, 1].map(|side| {
        let cap = s.partial_cap[side];
        prefix(&proof_points(&s.levels[side], cap, f, side), min_out, |x| match proof_out(cap, f, side, x) {
            Some(v) => Got::Out(v),
            None if full => Got::Revert,
            None => Got::Missing,
        })
    })
}
