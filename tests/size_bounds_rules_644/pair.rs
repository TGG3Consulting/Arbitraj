//! Файл: tests/size_bounds_rules_644/pair.rs
//! Что делает: один и тот же подбор без настройки size.bounds_by_rules и с ней на одном источнике; сверяет границы, тексты
//! отказов, лучший объём и пороги, считает котировки DEX. Кто вызывает: tests/size_bounds_rules_644.rs.
//! От чего зависит: arb::core::{size_search, size_curve}.

use arb::core::costs::{Calc, Source};
use arb::core::dirctx::DirCtx;
use arb::core::size::{Fail, Found, Params};
use arb::core::size_curve::SourceCurve;
use arb::core::size_search::search;

/// Что накоплено по сценам.
#[derive(Default, Debug)]
pub struct Sum {
    pub runs: u32,
    /// Котировок DEX: прежний подбор, с настройкой.
    pub dex: [u32; 2],
    pub fails: Vec<String>,
}

pub type Got = Result<Found<Calc>, Fail>;

/// Оба подбора: (прежний, с настройкой). `asked` — счётчик котировок DEX источника.
pub async fn both<S: Source>(
    cx: &DirCtx,
    src: &S,
    asked: &(dyn Fn() -> u32 + Sync),
    p: &Params,
    sum: &mut Sum,
) -> [Got; 2] {
    let mut on = p.clone();
    on.ext.by_rules = true;
    let mut c = SourceCurve { cx, src };
    let start = asked();
    let old = search(&mut c, p).await;
    let mid = asked();
    let new = search(&mut c, &on).await;
    sum.runs += 1;
    sum.dex[0] += mid - start;
    sum.dex[1] += asked() - mid;
    [old, new]
}

fn passes(f: &Found<Calc>, p: &Params) -> bool {
    let c = &f.best.data;
    p.ext.min_usd.is_none_or(|m| c.profit_usd >= m)
        && p.ext.min_pct.is_none_or(|m| c.profit_pct >= m)
}

/// Границы и отказ — те же, лучший объём не хуже, пороги проходят так же.
pub async fn same<S: Source>(
    cx: &DirCtx,
    src: &S,
    asked: &(dyn Fn() -> u32 + Sync),
    p: &Params,
    name: &str,
    sum: &mut Sum,
) {
    match both(cx, src, asked, p, sum).await {
        [Ok(old), Ok(new)] => {
            let edge = |f: &Found<Calc>| (f.choice.min_qty, f.choice.max_qty, f.choice.max_exact);
            assert_eq!(edge(&old), edge(&new), "{name}");
            assert!(new.best.invested <= p.budget, "{name}");
            // Предел size.max_evals прежний путь тратит на границы — тогда лучшие не сравнить.
            if !old.choice.capped {
                let (a, b) = (old.best.profit, new.best.profit);
                assert!(b >= a, "{name}: прибыль {a} стала {b}");
                assert_eq!(passes(&old, p), passes(&new, p), "{name}");
            }
        }
        [Err(old), Err(new)] => {
            assert_eq!(old, new, "{name}");
            sum.fails.push(new.to_string());
        }
        [old, new] => panic!(
            "{name}: прежний {:?}, с настройкой {:?}",
            old.map(|f| f.choice),
            new.map(|f| f.choice)
        ),
    }
}
