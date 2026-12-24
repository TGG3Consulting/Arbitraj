//! Файл: venues/bsc_dex/pools/rate_turn.rs
//! Что делает: решение 640-б — единственное место, где меняются удержанные курсы (rate_held.rs):
//! - turn — в начале накопительного круга и доводки полной сборки: курс сверяется у встречных X, чей пул «X — расчётная» попал в круг, и
//!   у новых X. Отличие хотя бы на одной контрольной сумме больше dex_dex.rate_step_pct — запись заменяется целиком, поколение новое; нет —
//!   запись прежняя. Сменились расчётная монета, порог, полоса или dex.v2_fee_pct — все записи заново;
//! - seed — первое наполнение, перед первой сборкой графа и в её потоке: карты ещё нет, круги не идут. Пишет, только пока сборка не отменена.
//!
//! Контрольные суммы: порог dex.min_pool_liquidity_usd и глубина в полосе самого глубокого пула «X — расчётная» — в обе стороны.
//! Пул записи стал недостоверным, уснул или пропал — dex_dex.rate_lost_s он участвует в сверке своей удержанной копией: чтение пачки
//! (depth_sync.rs freeze, admit.rs) длится секунды и лавины не даёт. Срок вышел — без него, и нового срока нет, пока пул не вернулся
//! или запись не заменена; пулов не осталось — запись снята.
//! Кто вызывает: pools/{graph_round, graph_full, graph_step}.rs.
//! От чего зависит: pools/{rate_held, depth_rate, graph_work, graph_snap, registry}.rs, quote/{rate, pool_quote, depth_band}.rs, num.rs.
//! Настройки: dex_dex.rate_step_pct, dex_dex.rate_lost_s, dex.min_pool_liquidity_usd, dex.depth_band_pct [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::num;
use super::super::quote::{depth_band, pool_quote, rate};
use super::depth_rate::{self, Rate};
use super::graph_snap;
use super::graph_work::Work;
use super::rate_held::{self, Basis, Point, Record, Rule, Table};
use super::registry::{Entry, Registry};

/// Общее у сверки всех X.
struct Env<'a> {
    ctx: &'a Ctx,
    reg: &'a Registry,
    rule: Rule,
    basis: Basis,
    now: Instant,
}

/// Начало круга (см. шапку). Принимает: окружение, реестр, карту (зависимые), изменённые пулы, «владелец текущий». Возвращает: таблицу круга;
/// None — курс с шагом не работает. Ошибок нет.
pub(super) fn turn(ctx: &Ctx, reg: &Registry, w: &Work, refs: &HashSet<PoolRef>, alive: &dyn Fn() -> bool) -> Option<Arc<Table>> {
    let held = reg.depth().held();
    let Some(env) = env(ctx, reg, &w.basis) else {
        if held.table().basis.is_some() {
            held.put(Arc::default(), None, 0, alive);
        }
        return None;
    };
    let old = held.table();
    let all = held.take_stale() || old.basis.as_ref() != Some(&env.basis);
    let xs = if all { w.counters().chain(old.records.keys().copied()).collect() } else { touched(&env, w, &old, refs) };
    if !xs.is_empty() && !write(&env, &old, xs, all, alive) && all {
        held.invalidate(); // Не записано: владелец сменился — «всё заново» остаётся новому.
    }
    Some(held.table())
}

/// Первое наполнение (см. шапку). Ошибок нет.
pub fn seed(ctx: &Ctx, reg: &Registry, basis: &graph_snap::Basis, alive: &dyn Fn() -> bool) {
    if let Some(env) = env(ctx, reg, basis) {
        let xs = reg.snapshot_all().iter().map(|e| e.usdt).filter(|x| *x != env.basis.usdt).collect();
        // Комиссия сменилась до этого места — расчёт её уже видит; не записано — отметка нужна следующему владельцу.
        let stale = reg.depth().held().take_stale();
        if !write(&env, &Table::default(), xs, true, alive) && stale {
            reg.depth().held().invalidate();
        }
    }
}

fn env<'a>(ctx: &'a Ctx, reg: &'a Registry, b: &graph_snap::Basis) -> Option<Env<'a>> {
    let rule = rate_held::rule(ctx)?;
    let (min, band) = (ctx.dec("dex.min_pool_liquidity_usd").ok()?, ctx.dec("dex.depth_band_pct").ok()?);
    let basis = Basis { usdt: b.usdt, usdt_dec: b.usdt_dec, min, band };
    Some(Env { ctx, reg, rule, basis, now: Instant::now() })
}

/// Чей курс сверять: другая сторона изменённых пулов «X — расчётная», если от X что-то зависит, и новые встречные. Ошибок нет.
fn touched(env: &Env, w: &Work, old: &Table, refs: &HashSet<PoolRef>) -> HashSet<Address> {
    let usdt = env.basis.usdt;
    // Срок пропавшего пула вышел (rate_cell.rs lapse) — его может не быть уже ни в карте, ни в реестре.
    let ended = |r: &Record| r.lost.keys().any(|p| refs.contains(p));
    let mut out: HashSet<Address> = old.records.iter().filter(|(_, r)| ended(r)).map(|(x, _)| *x).collect();
    for r in refs {
        let now = env.reg.entry(r).map(|e| (e.coin, e.usdt));
        for (a, b) in [w.sides(r), now].into_iter().flatten() {
            if let Some(x) = other(usdt, a, b)
                && (old.records.contains_key(&x) || w.depends(&x))
            {
                out.insert(x);
            }
            if b != usdt && !old.records.contains_key(&b) {
                out.insert(b);
            }
        }
    }
    out
}

/// Вторая сторона пары, если первая — `usdt`. Ошибок нет.
pub fn other(usdt: Address, a: Address, b: Address) -> Option<Address> {
    if a == usdt { Some(b) } else { (b == usdt).then_some(a) }
}

/// Сверка `xs` и замена таблицы. Возвращает: false — работа брошена, не записано. Ошибок нет.
fn write(env: &Env, old: &Table, xs: HashSet<Address>, all: bool, alive: &dyn Fn() -> bool) -> bool {
    let bridge = rate::bridge_settings(env.ctx);
    let mut records = if all { HashMap::new() } else { old.records.clone() };
    let mut moves = 0;
    for x in xs.into_iter().filter(|x| *x != env.basis.usdt) {
        // Курс через обёртку натива (мост Brokerbot) — живой: его пулы не только «X — расчётная».
        let live = bridge.as_ref().is_some_and(|b| depth_rate::bridged(b, x, env.basis.usdt));
        let was = old.records.get(&x);
        let new = if live { None } else { check(env, was, x, all) };
        moves += u64::from(new.as_ref().map(Record::generation) != was.map(Record::generation));
        match new {
            Some(r) => records.insert(x, r),
            None => records.remove(&x),
        };
    }
    // Срок, вышедший к сверке своей записи, учтён — владельца он больше не будит. Вышел, пока сверяли других, — разбудит сразу.
    let ends = records.values().flat_map(|w| w.lost.iter().map(move |(r, at)| (*at + env.rule.lost, r)).filter(move |d| d.0 > w.checked));
    let due = ends.min_by_key(|d| d.0).map(|(at, r)| (at, r.clone()));
    let table = Table { basis: Some(env.basis.clone()), records };
    let done = env.reg.depth().held().put(Arc::new(table), due, moves, alive);
    if done && moves > 0 {
        env.reg.shallow_memo().wake_now(); // Отбор мелких — по новому курсу (quote/shallow_rate.rs).
    }
    done
}

/// Запись X после сверки (см. шапку): прежняя, новая или None — курса нет. Ошибок нет.
fn check(env: &Env, was: Option<&Record>, x: Address, all: bool) -> Option<Record> {
    let mut pools = depth_rate::both(env.reg, x, env.basis.usdt);
    pools.retain(|e| e.valid && !e.asleep);
    let mut lost = HashMap::new(); // С какого момента недостоверен; срок вышел — отметка остаётся, пул в сверку не идёт.
    let have: HashSet<PoolRef> = pools.iter().map(|e| e.pool.reference.clone()).collect();
    for e in was.into_iter().flat_map(Record::pools).filter(|e| !have.contains(&e.pool.reference)) {
        let r = &e.pool.reference;
        let since = was.and_then(|w| w.lost.get(r).copied()).unwrap_or(env.now);
        lost.insert(r.clone(), since);
        if env.now < since + env.rule.lost {
            pools.push(e.clone());
        }
    }
    match was.filter(|w| !all && same(env, w, &pools, x)) {
        Some(w) => Some(Record { lost, checked: env.now, ..w.clone() }),
        None => {
            lost.retain(|_, since| env.now < *since + env.rule.lost); // Истёкших в новой записи нет.
            record(env, pools, x, lost)
        }
    }
}

/// Не ушёл ли курс дальше шага ни на одной контрольной сумме. Ошибок нет.
fn same(env: &Env, w: &Record, pools: &[Arc<Entry>], x: Address) -> bool {
    // Шаг — в миллионных долях процента: сравнение целыми числами, без переполнения.
    let scale = U256::from(100_000_000u64);
    let step = U256::from((env.rule.step * Decimal::from(1_000_000)).to_u128().unwrap_or(0));
    w.points.iter().all(|p| {
        let token = if p.sell { x } else { env.basis.usdt };
        rate::best_in(env.ctx, pools, x, token, p.amount).is_ok_and(|out| out.abs_diff(p.out) * scale <= p.out * step)
    })
}

/// Новая запись X. None — малую контрольную сумму не принял ни один пул. Ошибок нет.
fn record(env: &Env, pools: Vec<Arc<Entry>>, x: Address, lost: HashMap<PoolRef, Instant>) -> Option<Record> {
    let usdt = env.basis.usdt;
    let small = num::to_units(env.basis.min, env.basis.usdt_dec)?.max(U256::from(1));
    let next = env.ctx.next_block().map_err(|e| e.message);
    let depth = |e: &Arc<Entry>| depth_band::band_units(e, env.basis.band, &next).ok().map(|(buy, sell, _)| buy.max(sell));
    let large = pools.iter().filter(|e| e.usdt == usdt).filter_map(depth).max().filter(|l| *l > small);
    let mut points: Vec<Point> = Vec::new();
    let mut leaders: HashSet<PoolRef> = HashSet::new();
    let mut ask = |sell: bool, amount: U256| {
        let token = if sell { x } else { usdt };
        let all = pools.iter().filter_map(|e| {
            let s = pool_quote::swap(env.ctx, e, token, true, amount).ok().filter(|s| s.complete)?;
            Some((s.amount_out, e))
        });
        let (out, e) = all.max_by_key(|s| s.0)?;
        leaders.insert(e.pool.reference.clone());
        points.push(Point { sell, amount, out });
        Some(out)
    };
    for usd in [Some(small), large].into_iter().flatten() {
        if let Some(amount) = ask(false, usd) {
            ask(true, amount);
        }
    }
    points.first()?;
    let (first, rest): (Vec<_>, Vec<_>) = pools.into_iter().partition(|e| leaders.contains(&e.pool.reference));
    let marks = Arc::new(vec![env.reg.next_gen()]);
    let rate = Rate { marks, pools: Arc::new(first), bridge: None, rest: Some(Arc::new(rest)) };
    Some(Record { rate, points, lost, checked: env.now })
}
