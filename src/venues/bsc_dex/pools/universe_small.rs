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
//!   уже есть другой пул — слушаемый (реестр вселенной или рынка) или допущенный раньше в этом куске: монета с единственным пулом
//!   круга не даёт. Второй пул появился позже — мелкий возьмёт следующий проход или событие ликвидности;
//! - курсов мелкий пул не даёт (цена в нём ненадёжна). Предел не задан или 0, нет суммы пробы — как раньше: спит.
//!
//! Кто вызывает: pools/universe_screen.rs (screen).
//! От чего зависит: ctx.rs, quote/shallow_pick.rs (limit), quote/bases_liquid.rs (list), registry.rs, universe_prices.rs,
//! universe_screen.rs (Verdict).
//! Настройки: dex.shallow_pools_per_pair, check.probe_usdt [площадка DEX].

use std::cmp::Reverse;
use std::collections::HashSet;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use super::super::ctx::Ctx;
use super::super::quote::{bases_liquid, shallow_pick};
use super::discover::sorted;
use super::registry::Registry;
use super::universe_prices::{Pair, Prices};
use super::universe_screen::Verdict;

/// Разбирает Verdict.weak (см. шапку): подключаемые — в `on`, прочие — в спящие. Ошибок нет.
pub fn admit(ctx: &Ctx, reg: &Registry, prices: &Prices, v: &mut Verdict) {
    let probe = ctx.dec("check.probe_usdt").ok().filter(|p| *p > Decimal::ZERO);
    let n = shallow_pick::limit(ctx);
    let mut weak = std::mem::take(&mut v.weak);
    weak.sort_by_key(|(_, side)| Reverse(*side));
    let deep: Vec<Pair> = v.on.iter().map(|(x, _)| sorted(x.token0, x.token1)).collect();
    let mut linked = if weak.is_empty() { HashSet::new() } else { tokens(ctx, reg, prices, v) };
    for (p, side) in weak {
        // Уже слушается (повторный проход) — остаётся.
        if reg.contains(&super::universe_attach::reference(ctx, &p)) {
            v.on.push((p, side));
            continue;
        }
        let pair = sorted(p.token0, p.token1);
        let round = linked.contains(&p.token0) && linked.contains(&p.token1);
        let fits = round && probe.is_some_and(|x| side >= x) && {
            // Допущенные раньше могли ещё не дойти до реестра: берётся большее из двух счётов.
            let here = deep.iter().filter(|x| **x == pair).count();
            known(reg, pair).max(prices.small(&pair)) + here < n
        };
        if fits {
            prices.add_small(pair);
            linked.extend([p.token0, p.token1]);
            v.on.push((p, side));
        } else {
            v.asleep += 1;
            v.sleepers.push(p);
        }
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
