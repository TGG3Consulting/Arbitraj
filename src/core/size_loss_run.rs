//! Файл: core/size_loss_run.rs
//! Что делает: режим count короткой проверки убытка (решение 644, часть Б; size.loss_check). После границ подбора первой
//! пачкой считаются её объёмы (size_loss.rs volumes: оба конца уже посчитаны, новых — не больше двух), остаются в памяти
//! точек, и по ним решается, хватило ли бы их для отказа. Подбор идёт дальше целиком, ответ — за ним; потом хватило или нет
//! сверяется с ответом (size_loss_note.rs).
//! Только расчёт кандидата: коробку HELD ставит watch, предпроверка, refit и теневой расчёт идут без неё.
//! Не проверяются (size_loss_judge.rs): разные единицы и валюты сторон, внешний исполнитель, чужой источник цены,
//! докупка, обе стороны биржи или DEX.
//! Кто вызывает: core/candidates.rs (watch), core/size_search.rs (first, last), core/size_source.rs (active).
//! От чего зависит: core/{size_loss, size_loss_why, size_loss_note, size_loss_judge, window_dex, profit}.rs.
//! Настройки: size.loss_check (вся система, необязательная).

use std::cell::RefCell;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{Direction, VenueId};
use crate::settings::read::At;
use crate::settings::store::Store;

use super::engine::Core;
use super::profit::Verdict;
use super::size::{Curve, Params};
use super::size_loss::{Witness, volumes};
use super::size_loss_judge::moved;
use super::size_loss_note as note;
use super::size_loss_why::{Past, why, worst};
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

/// Итог проверки одного подбора.
#[derive(Debug, Clone)]
pub struct Held {
    pub loss: Loss,
    /// Сколько объёмов она добавила к подбору.
    pub added: u32,
    /// Почему подбор не полный: early — ранний выход 337, soft — мягкий срок, capped — size.max_evals, stop — сбой. None —
    /// полный. Отказ неполного подбора проверке не ответ.
    pub cut: Option<&'static str>,
    /// Отказа хватило бы, а среди посчитанных подбором объёмов есть проходящий оба порога: почему.
    pub found: Option<Past>,
}

/// Коробка расчёта: ядро, площадка DEX, начало (до первой котировки) и итог проверки.
struct Slot {
    core: Core,
    dex: Option<VenueId>,
    since: DateTime<Utc>,
    held: Option<Held>,
}

impl Slot {
    /// Класс объёма за пределом проверки. Принимает: свидетелей, на DEX ли продажа, сторону DEX объёма. Ошибок нет.
    fn why(&self, w: &[Witness], sells: bool, got: Option<&Witness>) -> Past {
        let changed = |g: &Witness| moved(&self.core, self.dex.as_ref()?, self.since, g);
        why(w, sells, got, changed)
    }
}

tokio::task_local! { static HELD: RefCell<Slot>; }

/// Расчёт брошен, не ответив (общий срок profit.calc_timeout_ms), — считается при сбросе.
struct Unanswered(bool);

impl Drop for Unanswered {
    fn drop(&mut self) {
        if self.0 {
            note::timeout();
        }
    }
}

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
    let mut waits = Unanswered(true);
    let work = Box::pin(work);
    let slot = Slot {
        core: core.clone(),
        dex: super::window_dex::dex_side(core, d).map(|x| x.0),
        since: Utc::now(),
        held: None,
    };
    let both = HELD.scope(RefCell::new(slot), async {
        let v = work.await;
        let past = HELD.with(|s| {
            let s = s.borrow();
            let (Loss::Enough(w, sells), Verdict::Accept(c)) = (&s.held.as_ref()?.loss, &v) else {
                return None;
            };
            Some(s.why(w, *sells, Witness::of(c, *sells).as_ref()))
        });
        (v, HELD.with(|s| s.borrow_mut().held.take()), past)
    });
    let (v, held, past) = both.await;
    waits.0 = false;
    if let Some(held) = held {
        note::settle(core, d, &held, &v, past);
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
    let held = Held {
        loss,
        added,
        // Снимет last: подбор дошёл до конца.
        cut: Some("stop"),
        found: None,
    };
    let _ = HELD.try_with(|h| h.borrow_mut().held = Some(held));
}

/// Что делает: конец подбора — полный ли он и нет ли среди уже посчитанных объёмов проходящего, хотя проверка отказала бы.
/// Новых котировок нет. Принимает: расчёты, был ли ранний выход, исчерпан ли предел (или мягкий срок). Ошибок нет.
pub fn last<C: Curve>(m: &Memo<'_, C>, early: bool, capped: bool) {
    let _ = HELD.try_with(|h| {
        let mut slot = h.borrow_mut();
        let Some(mut held) = slot.held.take() else {
            return;
        };
        held.cut = match (early, m.late(), capped) {
            (true, ..) => Some("early"),
            (_, true, _) => Some("soft"),
            (.., true) => Some("capped"),
            _ => None,
        };
        if let Loss::Enough(w, sells) = &held.loss {
            let gate = m.gate();
            let pass = m.map.values().flatten().filter(|p| gate.passes::<C>(p));
            let past = pass.map(|p| slot.why(w, *sells, C::witness(&p.data, *sells).as_ref()));
            held.found = worst(past);
        }
        slot.held = Some(held);
    });
}
