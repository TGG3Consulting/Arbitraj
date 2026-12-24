//! Файл: venues/bsc_dex/pools/universe_small.rs
//! Что делает: решение 620 (К27) — мелкие и перекошенные пулы решения 393 во вселенной. Предотбор (universe_screen.rs)
//! подключал пул только по порогу dex.min_pool_liquidity_usd, а рынок пускает и мелкий, если сумма пробы проходит хоть в
//! одну сторону, — не больше dex.shallow_pools_per_pair на пару. Теперь так же:
//! - пул ниже порога подключается, если на одной из его сторон денег не меньше суммы пробы (check.probe_usdt): столько
//!   он способен отдать; пройдёт ли обмен на деле, решают прежние проверки рынка на прочитанном состоянии
//!   (quote/side_fit.rs, shallow_pick.rs), и до них пул в круги не попадает;
//! - только паре, у которой пулов ещё меньше предела (реестр вселенной и рынка, этот кусок, допущенные раньше): у пары с
//!   глубоким пулом мелкий не нужен. Из кандидатов куска первым берётся самый денежный. Так растёт не больше предела
//!   слушателей на пару — нагрузка узла ограничена числом пар, а не числом пустых пулов сети;
//! - только если у каждой его монеты, кроме хабов (bases_liquid.rs list: якорь, обёртка натива, хабы волны 0, валюта выручки),
//!   есть другой пул — слушаемый (реестр вселенной или рынка) или допущенный в этом же куске, хоть и мелкий: монета с единственным
//!   пулом круга не даёт. Второй пул появился позже — мелкий возьмёт следующий проход или событие ликвидности;
//! - курсов мелкий пул не даёт (цена в нём ненадёжна). Предел не задан или 0, нет суммы пробы — как раньше: спит.
//!
//! Кто вызывает: pools/universe_screen.rs (screen).
//! От чего зависит: ctx.rs, quote/shallow_pick.rs (limit), quote/bases_liquid.rs (list), registry.rs, universe_prices.rs,
//! universe_screen.rs (Verdict).
//! Настройки: dex.shallow_pools_per_pair, check.probe_usdt [площадка DEX].

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;
use rust_decimal::Decimal;

use super::super::ctx::Ctx;
use super::super::quote::{bases_liquid, shallow_pick};
use super::discover::sorted;
use super::registry::Registry;
use super::universe_prices::{Pair, Prices};
use super::universe_screen::Verdict;
use super::universe_store::UniPool;

/// Разбирает Verdict.weak (см. шапку): подключаемые — в `on`, прочие — в спящие. Ошибок нет.
pub fn admit(ctx: &Ctx, reg: &Registry, prices: &Prices, v: &mut Verdict) {
    let probe = ctx.dec("check.probe_usdt").ok().filter(|p| *p > Decimal::ZERO);
    let n = shallow_pick::limit(ctx);
    let mut weak = std::mem::take(&mut v.weak);
    if weak.is_empty() {
        return;
    }
    weak.sort_by_key(|(_, side)| Reverse(*side));
    let deep: Vec<Pair> = v.on.iter().map(|(x, _)| sorted(x.token0, x.token1)).collect();
    let linked = tokens(ctx, reg, prices, v);
    let mut taken: HashMap<Pair, usize> = HashMap::new();
    let mut chosen = Vec::new();
    let mut out = Vec::new();
    for (p, side) in weak {
        // Уже слушается (повторный проход) — остаётся.
        if reg.contains(&super::universe_attach::reference(ctx, &p)) {
            v.on.push((p, side));
            continue;
        }
        let pair = sorted(p.token0, p.token1);
        let mine = taken.entry(pair).or_default();
        // Допущенные раньше могли ещё не дойти до реестра: берётся большее из двух счётов.
        let here = deep.iter().filter(|x| **x == pair).count();
        if probe.is_some_and(|x| side >= x) && known(reg, pair).max(prices.small(&pair) + *mine) + here < n {
            *mine += 1;
            chosen.push((p, side));
        } else {
            out.push(p);
        }
    }
    let chosen = joined(&linked, chosen, &mut out);
    v.asleep += out.len();
    v.sleepers.append(&mut out);
    for (p, side) in chosen {
        prices.add_small(sorted(p.token0, p.token1));
        v.on.push((p, side));
    }
}

/// Оставляет пулы, у каждой монеты которых есть другой пул — из `linked` или среди оставшихся; прочие — в `out`. Снятый пул мог
/// быть «другим» для соседа, поэтому отбор повторяется, пока что-то снимается. Ошибок нет.
fn joined(linked: &HashSet<Address>, mut list: Vec<(UniPool, Decimal)>, out: &mut Vec<UniPool>) -> Vec<(UniPool, Decimal)> {
    loop {
        let mut met: HashMap<Address, usize> = HashMap::new();
        for t in list.iter().flat_map(|(p, _)| [p.token0, p.token1]) {
            *met.entry(t).or_default() += 1;
        }
        let paired = |t: &Address| linked.contains(t) || met.get(t).is_some_and(|n| *n > 1);
        let (keep, drop): (Vec<_>, Vec<_>) = list.into_iter().partition(|(p, _)| paired(&p.token0) && paired(&p.token1));
        if drop.is_empty() {
            return keep;
        }
        out.extend(drop.into_iter().map(|x| x.0));
        list = keep;
    }
}

/// Монеты, у которых есть чем продолжить круг: хабы и монеты пулов реестров и этого куска. Ошибок нет.
fn tokens(ctx: &Ctx, reg: &Registry, prices: &Prices, v: &Verdict) -> HashSet<Address> {
    let mut out: HashSet<Address> = prices.anchors().into_iter().flat_map(|a| bases_liquid::list(ctx, a)).collect();
    let mut add = |r: &Registry| out.extend(r.snapshot().iter().flat_map(|e| [e.pool.token0, e.pool.token1]));
    add(reg);
    if let Some(p) = reg.peer() {
        add(p);
    }
    out.extend(v.on.iter().flat_map(|(x, _)| [x.token0, x.token1]));
    out
}

/// Сколько пулов пары уже слушают вселенная и рынок. Ошибок нет.
fn known(reg: &Registry, (a, b): Pair) -> usize {
    let one = |r: &Registry| r.pair_stamp(a, b).len() + r.pair_stamp(b, a).len();
    one(reg) + reg.peer().map_or(0, one)
}

#[cfg(test)]
#[path = "universe_small_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "universe_small_link_tests.rs"]
mod link_tests;
