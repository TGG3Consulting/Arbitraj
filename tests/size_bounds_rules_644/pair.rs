//! Файл: tests/size_bounds_rules_644/pair.rs
//! Что делает: один и тот же подбор без настройки size.bounds_by_rules и с ней на одном источнике; сверяет границы, тексты
//! отказов, лучший объём и пороги, считает котировки DEX. Кто вызывает: tests/size_bounds_rules_644.rs.
//! От чего зависит: arb::core::{size_search, size_curve}.

use arb::core::costs::{Calc, Source};
use arb::core::dirctx::DirCtx;
use arb::core::size::{Fail, Found, Params};
use arb::core::size_curve::SourceCurve;
use arb::core::size_search::search;
use rust_decimal::Decimal;

/// На сколько USDT лучшая прибыль может стать хуже, когда порогов не проходит ни прежний подбор, ни новый (отказ тот же).
/// Причина: оба ищут вершину с точностью до ширины уточнения, и случайная проба прежней бисекции могла лечь к ней чуть ближе.
/// Живой пример — запись Т11 № 2 с графом: убыток 0,16, разница 0,0000002. Проходит порог хоть один — допуска нет.
const SAME_REFUSAL: Decimal = Decimal::from_parts(1, 0, 0, false, 4);

/// Что накоплено по сценам.
#[derive(Default, Debug)]
pub struct Sum {
    pub runs: u32,
    /// Котировок DEX: прежний подбор, с настройкой.
    pub dex: [u32; 2],
    pub fails: Vec<String>,
    /// Нарушения: собираются по всем сценам, чтобы один прогон показал все.
    pub bad: Vec<String>,
    /// Сцена и верх прежнего подбора и нового.
    pub tops: Vec<(String, [Decimal; 2])>,
}

impl Sum {
    /// Паника — было хоть одно нарушение.
    pub fn ok(&self) {
        Self::all(std::slice::from_ref(self));
    }

    /// То же по нескольким суммам сразу: одна паника показывает нарушения всех.
    pub fn all(sums: &[Sum]) {
        let bad: Vec<&str> = sums.iter().flat_map(|s| &s.bad).map(|t| &t[..]).collect();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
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

/// Границы и отказ — те же, пороги проходят так же, лучший объём не хуже (допуск — только SAME_REFUSAL). Иначе — Sum::bad.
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
            let tops = [old.choice.max_qty, new.choice.max_qty];
            sum.tops.push((name.to_string(), tops));
            if edge(&old) != edge(&new) || new.best.invested > p.budget {
                let (a, b) = (edge(&old), edge(&new));
                sum.bad.push(format!("{name}: границы {a:?} стали {b:?}"));
            }
            // Предел size.max_evals прежний путь тратит на границы — тогда лучшие не сравнить.
            if old.choice.capped {
                return;
            }
            let (a, b) = (old.best.profit, new.best.profit);
            let (was, now) = (passes(&old, p), passes(&new, p));
            let room = if was || now {
                Decimal::ZERO
            } else {
                SAME_REFUSAL
            };
            if b < a {
                println!("{name}: прибыль {a} стала {b}, проходит {was} и {now}");
            }
            if was != now || b + room < a {
                let text = format!("{name}: прибыль {a} стала {b}, проходит {was} и {now}");
                sum.bad.push(text);
            }
        }
        [Err(old), Err(new)] => {
            if old != new {
                sum.bad.push(format!("{name}: отказ «{old}» стал «{new}»"));
            }
            sum.fails.push(new.to_string());
        }
        [old, new] => {
            let (a, b) = (old.map(|f| f.choice), new.map(|f| f.choice));
            sum.bad
                .push(format!("{name}: прежний {a:?}, с настройкой {b:?}"));
        }
    }
}
