//! Файл: venues/bsc_dex/pools/ambient_order.rs
//! Что делает: решение 581 (Б1) — слова формулы Ambient перед сделкой без новых запросов. Фон читает их цепочкой из трёх
//! пачек (pools/ambient_formula.rs words); здесь список слов берётся из фона целиком и едет попутчиком лесенки:
//! - с покупкой — все слова по фоновой карте (plan): кривая, terminus, mezzanine, уровни отмеченных тиков;
//! - с продажей — то, чего не хватило по свежим словам: новые тики и соседние слова, если цена ушла;
//! - недостающее слово — формула кончается перед ним (State.proven, math/ladder_proof.rs prefix), дальше хорда.
//!
//! Кто вызывает: pools/ambient_levels.rs (load).
//! От чего зависит: pools/{ambient_formula, order_read}.rs, math/{croc_impact, ladder_proof}.rs, quote/side_fit.rs.
//! Настройки: dex.tick_words (окно слов), dex.load_batch (через Rider), dex.quoter_max_diff_pct.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use alloy_primitives::{Address, B256, U256};

use crate::core::types::PoolState;
use crate::core::types::ambient::{Formula, State};

use super::super::ctx::Ctx;
use super::super::math::croc_impact::{self as ci, Reads, Stop};
use super::super::math::croc_census::mezz_key;
use super::super::math::croc_roll::tick_at;
use super::super::math::ladder_proof::{self, Got};
use super::ambient_formula::{plan, slot_call, width, word};
use super::order_read::Rider;
use super::registry::Entry;

/// Попутчик лесенки и слоты его вызовов, по порядку.
#[derive(Default)]
pub(super) struct Words {
    pub rider: Rider,
    slots: Vec<B256>,
    n: i32,
}

/// Состояние фоновой записи с формулой. Ошибок нет.
fn formula(bg: &Entry) -> Option<(&State, &Formula)> {
    match &bg.pool.state {
        PoolState::Ambient(s) => Some((s, s.formula.as_deref()?)),
        _ => None,
    }
}

impl Words {
    /// Слова по фоновой карте; пусто — формулы в фоне нет или dex.tick_words не задана. Ошибок нет.
    pub fn ask(c: &Ctx, dex: Address, bg: Option<&Entry>) -> Self {
        let mut w = Self::default();
        if let (Some((_, f)), Ok(n)) = (bg.and_then(formula), width(c)) {
            w.n = n;
            w.push(dex, plan(f.pool_hash, &f.words, n));
        }
        w
    }
    fn push(&mut self, dex: Address, slots: Vec<B256>) {
        self.rider.push(slots.iter().map(|k| slot_call(dex, *k)));
        self.slots.extend(slots);
    }
    /// Прочитанные слова. Ошибок нет.
    fn got(&self) -> HashMap<B256, U256> {
        let rows = self.rider.rows().iter().map(|r| word(r.as_ref().ok()?).ok());
        self.slots.iter().zip(rows).filter_map(|(k, v)| Some((*k, v?))).collect()
    }
    /// Дозапрос по свежим словам: слоты, которых в очереди ещё нет. Ошибок нет.
    pub fn more(&mut self, dex: Address, h: B256) {
        if self.slots.is_empty() {
            return;
        }
        let asked: HashSet<B256> = self.slots.iter().copied().collect();
        let fresh = plan(h, &self.got(), self.n).into_iter().filter(|k| !asked.contains(k)).collect();
        self.push(dex, fresh);
    }
    /// Состояние перед сделкой: формула по прочитанным словам; потеря — в журнал (order_read::lost). Ошибок нет.
    pub fn attach(&self, c: &Ctx, bg: Option<&Entry>, mut s: State) -> State {
        let Some((e, (was, _))) = bg.and_then(|e| Some((e, formula(e)?))) else {
            return s;
        };
        let f = Formula { pool_hash: s.market.id(), words: self.got() };
        let mut differs = false;
        let mut why = "кривая пула не влезла в пачку лесенки (dex.load_batch) или не прочитана".to_string();
        if ci::curve(&Reads { hash: f.pool_hash, words: &f.words }).is_ok() {
            if let Ok(min_out) = super::super::quote::side_fit::min_units(c) {
                s.proven = proven(&s, &f, min_out);
                s.exact = s.proven.map(|n| n > 0);
            }
            let all = [0, 1].map(|i| s.levels[i].len());
            differs = (0..2).any(|side| ladder_proof::differs(&s.levels[side], |x| got(&f, side, x)));
            why = match differs {
                true => "формула не совпала с точками лесенки".to_string(),
                false => format!("слов карты тиков хватило на {:?} первых точек из {all:?}", s.proven),
            };
            s.formula = Some(Arc::new(f));
        }
        let tail = |s: &State| super::order_read::tail(s.exact, s.proven, &s.levels);
        super::order_read::lost(c, e, (tail(was), tail(&s)), &why, self.rider.cut() && !differs);
        s
    }
}

/// Сколько вызовов у формулы состояния `s`, метка (слово terminus цены) и остаются ли все доказанные точки, если приехали
/// первые k слов списка (pools/order_fit.rs). Ошибок нет.
pub(super) fn fit(s: &State, n: i32, min_out: U256) -> (usize, i64, impl Fn(usize) -> bool + '_) {
    let f = s.formula.as_deref().filter(|_| s.exact.contains(&true));
    let order = f.map(|f| plan(f.pool_hash, &f.words, n)).unwrap_or_default();
    let all = order.len();
    let curve = f.and_then(|f| ci::curve(&Reads { hash: f.pool_hash, words: &f.words }).ok());
    let mark = curve.and_then(|(c, _, _)| tick_at(c.price).ok()).map_or(0, |t| i64::from(mezz_key(t)));
    let holds = move |k: usize| {
        let Some(f) = f else {
            return false;
        };
        let words = order.iter().take(k).filter_map(|w| Some((*w, *f.words.get(w)?))).collect();
        let now = proven(s, &Formula { pool_hash: f.pool_hash, words }, min_out);
        (0..2).all(|i| !s.exact[i] || now[i] >= s.proven[i])
    };
    (all, mark, holds)
}

/// Сколько первых точек каждой стороны доказано по неполным словам (чистая). Ошибок нет.
pub fn proven(s: &State, f: &Formula, min_out: U256) -> [usize; 2] {
    [0, 1].map(|side| {
        ladder_proof::prefix(&s.levels[side], min_out, |x| got(f, side, x))
    })
}

/// Ответ формулы на точку по неполным словам. Ошибок нет.
fn got(f: &Formula, side: usize, x: U256) -> Got {
    match ci::swap_out(f, side, x) {
        Ok(v) => Got::Out(v),
        Err(Stop::Missing(_)) => Got::Missing,
        Err(Stop::Revert) => Got::Revert,
    }
}
