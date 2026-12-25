//! Файл: tests/size_bounds_rules_644/pair.rs
//! Что делает: один и тот же подбор без настройки size.bounds_by_rules и с ней на одном источнике; сверяет границы, тексты
//! отказов, лучший объём и пороги, считает котировки DEX. Кто вызывает: tests/size_bounds_rules_644.rs.
//! От чего зависит: arb::core::{size_search, size_curve}.

use arb::core::costs::{Calc, Source};
use arb::core::dirctx::DirCtx;
use arb::core::size::{Curve, Fail, Found, Params};
use arb::core::size_curve::SourceCurve;
use arb::core::size_search::search;
use rust_decimal::Decimal;

/// На сколько USDT лучшая прибыль может стать хуже, когда порогов не проходит ни прежний подбор, ни новый (отказ тот же).
/// Причина: оба ищут вершину с точностью до ширины уточнения, и случайная проба прежней бисекции могла лечь к ней чуть ближе.
/// Живой пример — запись Т11 № 2 с графом: убыток 0,16, разница 0,0000002. Проходит порог хоть один — допуска нет.
const SAME_REFUSAL: Decimal = Decimal::from_parts(1, 0, 0, false, 4);

/// Меньше одной единицы монеты с 18 знаками: такой «недобор» глубины — округление последнего знака Decimal, не глубина.
const ATOM: Decimal = Decimal::from_parts(1, 0, 0, false, 18);

/// Новый верх выше прежнего, и отказ сразу над прежним подтверждён полным расчётом.
#[derive(Debug)]
pub struct Raised {
    pub name: String,
    /// Сколько монет не хватило по тексту отказа; None — отказ другой.
    pub short: Option<Decimal>,
    pub text: String,
}

/// Что накоплено по сценам.
#[derive(Default, Debug)]
pub struct Sum {
    pub runs: u32,
    /// Котировок DEX: прежний подбор, с настройкой.
    pub dex: [u32; 2],
    pub fails: Vec<String>,
    /// Нарушения: собираются по всем сценам, чтобы один прогон показал все.
    pub bad: Vec<String>,
    pub raised: Vec<Raised>,
}

impl Sum {
    /// Паника — было хоть одно нарушение или верх стал выше.
    pub fn ok(&self) {
        Self::all(std::slice::from_ref(self), &[]);
    }

    /// Все нарушения всех сумм одной паникой. Верх выше прежнего — только у сцен `dust` и только из-за округления.
    pub fn all(sums: &[Sum], dust: &[&str]) {
        let fresh = |r: &&Raised| {
            let tiny = r.short.is_some_and(|x| x > Decimal::ZERO && x < ATOM);
            !(tiny && dust.contains(&r.name.as_str()))
        };
        let up = sums.iter().flat_map(|s| s.raised.iter().filter(fresh));
        let bad = sums.iter().flat_map(|s| s.bad.iter());
        let all: Vec<&str> = bad.chain(up.map(|r| &r.text)).map(|t| &t[..]).collect();
        assert!(all.is_empty(), "{}", all.join("\n"));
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

/// Отказ DEX сразу над прежним верхом `max` и пройденный новый верх `top` — полным расчётом. Возвращает текст отказа;
/// None — отказа нет, он по бюджету или новый верх сам не проходит.
async fn hole<S: Source>(
    cx: &DirCtx,
    src: &S,
    p: &Params,
    max: Decimal,
    top: Decimal,
) -> Option<String> {
    let mut c = SourceCurve { cx, src };
    let good = c.at(top).await.is_ok_and(|x| x.invested <= p.budget);
    match c.at(max + p.step).await {
        Err(Fail::TooLarge(t)) if good => Some(t),
        _ => None,
    }
}

/// Сколько не хватило: «… глубины хватает на X из Y» → Y − X.
fn short(text: &str) -> Option<Decimal> {
    let (_, tail) = text.rsplit_once("глубины хватает на ")?;
    let (got, need) = tail.split_once(" из ")?;
    Some(need.parse::<Decimal>().ok()? - got.parse::<Decimal>().ok()?)
}

/// Границы и отказ — те же, пороги проходят так же, лучший объём не хуже (допуск — только SAME_REFUSAL). Иначе — Sum::bad.
/// Верх выше прежнего при подтверждённом отказе между ними — Sum::raised (дальше решает Sum::all).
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
            let (a, b) = (edge(&old), edge(&new));
            let text = format!("{name}: границы {a:?} стали {b:?}");
            // Выше может стать только верх: низ и «верх найден точно» — те же.
            let up = b.1 > a.1 && (a.0, a.2) == (b.0, b.2);
            let why = if up {
                hole(cx, src, p, a.1, b.1).await
            } else {
                None
            };
            if let Some(why) = why {
                let (x, y) = (&old.best, &new.best);
                let best = format!("лучший {} и {}", x.qty, y.qty);
                let profit = format!("прибыль {} и {}", x.profit, y.profit);
                let text = format!("{text}; {best}; {profit}; над прежним верхом: {why}");
                println!("{text}");
                sum.raised.push(Raised {
                    name: name.to_string(),
                    short: short(&why),
                    text,
                });
            } else if a != b {
                sum.bad.push(text);
            }
            if new.best.invested > p.budget {
                let spent = new.best.invested;
                sum.bad
                    .push(format!("{name}: списание {spent} больше бюджета"));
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
