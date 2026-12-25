//! Файл: core/size_loss_run.rs
//! Что делает: режим count короткой проверки убытка (решение 644, часть Б; size.loss_check). После границ подбора первой
//! пачкой считаются её объёмы (size_loss.rs volumes: оба конца уже посчитаны, новых — не больше двух), остаются в памяти
//! точек, и по ним решается, хватило ли бы их для отказа. Подбор идёт дальше целиком, ответ — за ним; потом хватило или нет
//! сверяется с ответом (size_loss_note.rs).
//! Только расчёт кандидата: коробку HELD ставит watch, предпроверка, refit и теневой расчёт идут без неё.
//! Не проверяются: разные единицы и валюты сторон, внешний исполнитель, докупка, обе стороны биржи или DEX.
//! Кто вызывает: core/candidates.rs (watch), core/size_search.rs (first), core/size_source.rs (judge, active).
//! От чего зависит: core/{size_loss, size_loss_note, size_live, frozen, ride_quote, profit}.rs.
//! Настройки: size.loss_check (вся система, необязательная).

use std::cell::RefCell;

use rust_decimal::Decimal;

use crate::core::types::{Direction, Side};
use crate::gateway::rate_bound::DexBound;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::costs::Calc;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::profit::Verdict;
use super::size::{Curve, Params};
use super::size_loss::{Witness, enough, volumes};
use super::size_loss_note as note;
use super::size_memo::Memo;

/// Имя настройки.
pub const NAME: &str = "size.loss_check";

/// Что сказала короткая проверка.
#[derive(Debug, Clone)]
pub enum Loss {
    /// Отказа хватило бы; свидетели и сторона DEX (true — продажа) — на случай, если подбор ответит иначе.
    Enough(Vec<Witness>, bool),
    Open,
    /// Не проверяется: класс причины.
    Na(&'static str),
}

/// Итог проверки и сколько объёмов она добавила к подбору.
type Held = Option<(Loss, u32)>;

tokio::task_local! { static HELD: RefCell<Held>; }

/// Режим count задан. Ошибок нет.
fn on(s: &Store) -> bool {
    s.text(NAME, At::default()).is_ok_and(|v| v == "count")
}

/// Идёт ли расчёт кандидата с проверкой. Ошибок нет.
pub(super) fn active() -> bool {
    HELD.try_with(|_| ()).is_ok()
}

/// Что делает: расчёт кандидата, а при заданной настройке — ещё и сверка проверки с ответом. Ответ не меняется. Принимает:
/// ядро, направление, расчёт. Возвращает: его ответ. Ошибок нет.
pub async fn watch(core: &Core, d: &Direction, work: impl Future<Output = Verdict>) -> Verdict {
    if !on(&core.inner.deps.settings) {
        return work.await;
    }
    let work = Box::pin(work);
    let both = HELD.scope(RefCell::new(None), async {
        let v = work.await;
        (v, HELD.with(RefCell::take))
    });
    let (v, held) = both.await;
    if let Some((loss, added)) = held {
        note::settle(core, d, &v, loss, added);
    }
    v
}

/// Что делает: первая пачка и проверка (см. шапку). Принимает: расчёты, параметры, границы. Ошибок нет: сбой точки увидит
/// сам подбор.
pub async fn first<C: Curve>(m: &mut Memo<'_, C>, p: &Params, lo: u64, hi: u64) {
    let (Some(usd), Some(pct)) = (p.ext.min_usd, p.ext.min_pct) else {
        return;
    };
    let before = m.evals();
    let ns = volumes(lo, hi);
    m.at_many(&ns).await;
    let added = m.evals() - before;
    let Memo { curve, map, .. } = m;
    let ok = |n: &u64| map.get(n)?.as_ref().ok();
    let ends = ok(&lo)
        .zip(ok(&hi))
        .filter(|x| x.1.invested > Decimal::ZERO);
    let loss = match ends {
        None => Loss::Na("ends"),
        Some((_, top)) => {
            // Выше наибольшего объёма бюджет пустит не дальше: списание за единицу с объёмом не падает.
            let end = top.qty * p.budget / top.invested;
            let seen: Vec<&C::Data> = ns.iter().filter_map(ok).map(|x| &x.data).collect();
            curve.loss(&seen, end, (usd, pct)).await
        }
    };
    let _ = HELD.try_with(|h| *h.borrow_mut() = Some((loss, added)));
}

/// Что делает: хватает ли расчётов `seen` для отказа. Стакан биржи — один снимок на всю проверку. Принимает: ядро,
/// контекст, полные расчёты по возрастанию объёма, предел объёма по бюджету, пороги (прибыль, %). Ошибок нет.
pub(super) async fn judge(
    core: &Core,
    cx: &DirCtx,
    seen: &[&Calc],
    end: Decimal,
    min: (Decimal, Decimal),
) -> Loss {
    let d = &cx.dir;
    let sells = match (&cx.pair_a, &cx.pair_b) {
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => return Loss::Na("sides"),
    };
    if !cx.units_b_per_a.is_identity() || cx.quote.first() != cx.quote.get(1) {
        return Loss::Na("settlement");
    }
    if super::profit::final_external(core, d) {
        return Loss::Na("kyber");
    }
    if !super::ride_quote::idle(core, d) {
        return Loss::Na("ride");
    }
    let found: Option<Vec<Witness>> = seen.iter().map(|c| Witness::of(c, sells)).collect();
    let Some(w) = found else {
        return Loss::Na("price");
    };
    let (venue, side) = if sells {
        (&d.buy_on, Side::Buy)
    } else {
        (&d.sell_on, Side::Sell)
    };
    let Ok(book) = super::frozen::side(core, d, venue, side).await else {
        return Loss::Na("stale");
    };
    let sides = if sells {
        [Some(&book), None]
    } else {
        [None, Some(&book)]
    };
    // Курс DEX в границе — любой: прямые стороны DEX берутся из свидетелей (size_loss.rs).
    let any = DexBound {
        rho: Decimal::ONE,
        ..DexBound::default()
    };
    let base = match super::size_live::bound_sides(core, cx, sides, Some(&any)).await {
        Ok(b) => b,
        Err((class, _)) => return Loss::Na(class),
    };
    match enough(&base, cx, sells, &w, end, min) {
        Some(true) => Loss::Enough(w, sells),
        Some(false) => Loss::Open,
        None => Loss::Na("overflow"),
    }
}
