//! Файл: venues/bsc_dex/quote/cycle_grade.rs
//! Что делает: решение 583 (часть F, суд п. 6; Н1 суда, Н8, Н15) — оценка стороны ребра для отбора кругов DEX ↔ DEX и
//! сравнение кругов (вынесено из quote/cycle_rank.rs, файл был больше 200 строк). Раньше отбор не видел ни сверки, ни
//! включателя DEX, ни coin.blocked, ни статических отказов select: круги через стороны, которые select всё равно
//! отвергнет, занимали верх dex_dex.max_cycles, а годные не доходили до расчёта. Теперь сторона ребра:
//! - Плохая — статический отказ select (quote/select_static.rs head, sleep, tail: недостоверный, пустой, спит, DEX
//!   выключена или вид сменился, Infinity Stable, banned, крючок), итог сверки Some(Err) или пауза (check/quoter_sides.rs;
//!   «в нашу сторону» решения 581 — это Ok), токен ребра в coin.blocked (cycle_bases.rs blocked), пул Uniswap V4 с
//!   нативной монетой (pools/v4_native.rs, исполнения нет — Б5), пара, пускающая только свой роутер (решение 625), проба налога откатилась на двух блоках подряд или пути
//!   исполнения нет (check/probe_fail.rs refusal, решение 597). Круг с плохой стороной в отбор не идёт, причина — в
//!   счётчики прохода (Ranked.bad, пример — Ranked.bad_example → строка итога, cycle_tally.rs);
//! - Ждёт — сверки стороны ещё нет, у вселенной — и крючок ещё не измерен (решение 639), газ или налог стороны не измерен пробой, Disk-факт пробы просрочен (решение 583 A); такие пулы отобранных кругов — ярус 0 пробы
//!   (check/probe_want.rs, пишет cycle_scan.rs);
//! - Годная — иначе.
//!
//! Порядок кругов (cmp): ярус круга ↑ (0 — все стороны годные, 1 — есть ждущая), затем прежний порядок решения 404:
//! глубокий ↓, курс ↓, глубина узкого места ↓, ключ ↑; порог отсечения — (ярус, глубокий, курс). Годные круги между
//! собой — в прежнем порядке (И6); годный никогда не ниже ждущего.
//! Оценка — раз на сторону ребра за проход (память Grades в cycle_rate.rs Rates), факты пула — pool_arc без замка.
//! Без Grades (Rates::new без graded — тесты, первый список отбора проверок pools/universe_select.rs) ярус всех сторон 0:
//! отбор как до 583. Вселенная — решение 606: проход — quote/cycle_uni_grade.rs, отбор проверок — refusing, refused.
//! Кто вызывает: quote/cycle_rate.rs (Rates::grade), quote/cycle_rank.rs (cmp, rank), quote/cycle_scan.rs (graded).
//! От чего зависит: quote/select_static.rs, quote/cycle_bases.rs (blocked), pools/{v4_native_gate, router_only}.rs, check/state.rs.
//! Настройки: через select_static — dex.kind, dex.pool_enabled и адреса [DEX], dex.stable_hooks, hooks.*; coin.blocked.

use std::cmp::{Ordering, Reverse};

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::Side;

use super::super::check::quoter_verify::HOOK_WAIT;
use super::super::check::state::{Checks, PoolFacts};
use super::super::ctx::Ctx;
use super::super::pools::graph::{Edge, Graph};
use super::super::pools::registry::Entry;
use super::super::pools::router_only;
use super::super::pools::v4_native_gate::{self, Gate};
use super::select_static::HOOK_NOT_YET;

/// Ярус стороны: Ok(0) — годная, Ok(1) — ждёт, Err — плохая (причина, текст как у select где он есть).
pub type Tier = Result<u8, String>;

/// Ярус «годная».
pub const GOOD: u8 = 0;
/// Ярус «ждёт» (сверки нет, газ или налог стороны не измерен).
pub const WAIT: u8 = 1;

/// Память оценок одного прохода: итоги сверки, газ и налоги — из этих итогов.
pub struct Grades {
    pub(super) checks: Checks,
    memo: Vec<Option<Tier>>,
    /// Решение 606 (606-1): отбор проверок — ждущая сторона наравне с годной, вне отбора только плохая.
    flat: bool,
}

impl Grades {
    /// Память на `slots` сторон рёбер (2 на ребро). Принимает: итоги проверок рынка, число сторон. Ошибок нет.
    pub fn new(checks: Checks, slots: usize) -> Grades {
        Grades {
            checks,
            memo: vec![None; slots],
            flat: false,
        }
    }

    /// Ярус стороны `slot` пула `e` (вход `token_in`) — из памяти или посчитан один раз. Ошибок нет.
    pub fn get(&mut self, ctx: &Ctx, slot: usize, e: &Entry, token_in: Address) -> Tier {
        if let Some(t) = &self.memo[slot] {
            return t.clone();
        }
        let side = if token_in == e.coin { Side::Sell } else { Side::Buy };
        let facts = self.checks.pool_arc(&e.pool.reference);
        let t = grade(ctx, e, &facts, side).map(|t| if self.flat { GOOD } else { t });
        self.memo[slot] = Some(t.clone());
        t
    }
}

/// Ярус стороны пула (см. шапку). Принимает: окружение, запись, факты пула, сторону. Ошибок нет.
pub fn grade(ctx: &Ctx, e: &Entry, facts: &PoolFacts, side: Side) -> Tier {
    // Решение 625: такую пару не берут ни шаг исполнителя, ни бандл Universal Router — круг неисполним (exec/cycle_gate.rs).
    if router_only::on(ctx.place.id, &e.pool.reference) {
        return Err(router_only::WHY.into());
    }
    super::select_static::head(ctx, e)?;
    super::select_static::sleep(e)?;
    let hook = waits(ctx, super::select_static::tail(ctx, e, facts, side, super::pool_role::Role::Whole))?;
    // Решение 584: нативный V4 — ворота круга (v7 кошельков DEX ↔ DEX / заёмщиков или бандл UR); S = нет — как в 583.
    if !v4_native_gate::allows(ctx, e, Gate::Cycle) {
        return Err(v4_native_gate::refusal(ctx, e, Gate::Cycle));
    }
    for t in [e.coin, e.usdt] {
        if super::cycle_bases::blocked(ctx, t) {
            return Err(format!("токен {t:#x} в ручном чёрном списке coin.blocked"));
        }
    }
    if facts.quoter.paused(side) {
        return Err(format!("сторона пула на паузе по сверке с квотером ({:?})", e.pool.reference));
    }
    let quoted = facts.quoter.side(side);
    if let Some(Err(why)) = quoted
        && !(ctx.universe && why == HOOK_WAIT)
    {
        return Err(why.clone());
    }
    // Решение 597: проба откатывается подряд или пути исполнения нет — вне отбора, а не вечное «ждёт».
    if let Some(why) = super::super::check::probe_fail::refusal(ctx, e, facts) {
        return Err(why);
    }
    if hook || !matches!(quoted, Some(Ok(()))) {
        return Ok(WAIT);
    }
    let gas = match side {
        Side::Buy => facts.gas_buy,
        Side::Sell => facts.gas_sell,
    };
    let tax = facts.taxes.as_ref().and_then(|t| t.side(side));
    // Решение 583 (A, Б3): Disk-факт после срока — ждёт свежей пробы (check/facts_use.rs fresh).
    let fresh = super::super::check::facts_use::fresh(facts).is_ok();
    Ok(if gas.is_some() && tax.is_some() && fresh { GOOD } else { WAIT })
}

/// Решение 639 (639-1): неизмеренный крючок у вселенной — ждёт, а не плохая: её проверки меряют крючки только отобранных
/// пулов, и плохая сторона не измерилась бы никогда. У рынка (меряет все) — отказ, как раньше. Принимает: итог
/// select_static::tail. Возвращает: true — ждёт замера. Ошибки: прочие отказы — как есть.
fn waits<T>(ctx: &Ctx, tail: Result<T, String>) -> Result<bool, String> {
    match tail {
        Err(why) if ctx.universe && why == HOOK_NOT_YET => Ok(true),
        r => r.map(|_| false),
    }
}

/// Решение 606 (606-1): есть ли у круга `path` плохая сторона по итогам проверок `checks`. Ошибок нет.
pub fn refused(ctx: &Ctx, checks: &Checks, path: &super::route_paths::RoutePath) -> bool {
    path.steps.iter().any(|s| {
        let e = &s.edge.entry;
        let side = if s.token_in == e.coin { Side::Sell } else { Side::Buy };
        grade(ctx, e, &checks.pool_arc(&e.pool.reference), side).is_err()
    })
}

/// Ключ порядка круга-кандидата отбора (решение 404 + ярус 583).
pub struct Key<'a> {
    pub tier: u8,
    pub deep: bool,
    pub score: Decimal,
    pub depth: Option<Decimal>,
    pub key: &'a [u8],
}

/// Полный порядок кругов: лучший первым (ярус ↑, глубокий ↓, курс ↓, глубина ↓, ключ ↑). Ошибок нет.
pub fn cmp(a: &Key, b: &Key) -> Ordering {
    a.tier
        .cmp(&b.tier)
        .then(b.deep.cmp(&a.deep))
        .then(b.score.cmp(&a.score))
        .then(b.depth.cmp(&a.depth))
        .then(a.key.cmp(b.key))
}

/// Ранг для порога отсечения: больше — лучше (ярус ↑ как Reverse, глубокий, курс). Ошибок нет.
pub fn rank(tier: u8, deep: bool, score: Decimal) -> (Reverse<u8>, bool, Decimal) {
    (Reverse(tier), deep, score)
}

/// Решение 583 (F, В3 критики: вынесено из cycle_rate.rs) — память прохода с оценкой сторон рёбер.
impl super::cycle_rate::Rates {
    /// Решение 583 (F): память с оценкой сторон рёбер по итогам проверок `checks` (quote/cycle_grade.rs). Ошибок нет.
    pub fn graded(mut self, checks: Checks) -> Self {
        self.grades = Some(Grades::new(checks, self.side.len()));
        self
    }

    /// Решение 606 (606-1): память, где плохие стороны вне отбора, а ждущие — в прежнем порядке с годными (их и надо
    /// проверить). Кто вызывает: pools/universe_select.rs. Ошибок нет.
    pub fn refusing(self, checks: Checks) -> Self {
        let mut r = self.graded(checks);
        r.grades.iter_mut().for_each(|g| g.flat = true);
        r
    }

    /// Решение 583 (F): ярус стороны ребра i при входе token_in (cycle_grade.rs Tier); без оценки — годная. Ошибок нет.
    pub fn grade(&mut self, ctx: &Ctx, g: &Graph, i: usize, token_in: Address) -> Tier {
        let e = g.edge(i);
        match self.grades.as_mut() {
            Some(gr) => gr.get(ctx, slot(e, i, token_in), &e.entry, token_in),
            None => Ok(GOOD),
        }
    }
}

/// Индекс ребра-стороны: i·2 + (вход — монета пула). Ошибок нет.
pub(super) fn slot(e: &Edge, i: usize, token_in: Address) -> usize {
    i * 2 + usize::from(token_in == e.entry.coin)
}
