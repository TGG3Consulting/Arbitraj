//! Файл: core/size_rule_note.rs
//! Что делает: счётчики границ по правилам (решение 644) и запись size.bounds_by_rules в журнал раз в минуту: сколько границ
//! подтвердилось, сколько котировок DEX не понадобилось, сколько раз вернулись к прежней бисекции и почему. Второго расчёта
//! для сверки нет: сэкономленное — это пробы, на которых прежняя бисекция спросила бы DEX (её пробы сверх нужных не считаем,
//! поэтому на деле не меньше). Возврат к прежней бисекции стоит до одного лишнего полного расчёта — поле extra.
//! gaps — в скольких подборах DEX отказал посреди отрезка (для части А это место потерь): по уже посчитанным точкам, вид
//! отказа — из самой точки, имени DEX в ней нет.
//! Кто вызывает: size_rule_bounds.rs (search, kept, back), size_search.rs (gap), size_source.rs (tick), size_loss_note.rs (Minute).
//! От чего зависит: engine.rs, deps.rs (журнал). Настройки: нет.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use serde_json::json;

use crate::storage::journal::Level;

use super::engine::Core;
use super::size::{Curve, Fail};
use super::size_memo::Memo;

/// Раз в сколько секунд запись (задание 644: раз в минуту).
const EVERY_S: u64 = 60;

/// Какая граница.
#[derive(Clone, Copy, Debug)]
pub(super) enum Side {
    Top,
    Low,
}

/// Почему граница не подтвердилась.
#[derive(Clone, Copy, Debug)]
pub(super) enum Why {
    /// Полный расчёт отверг саму границу: верх — глубина DEX, низ — минимум, которого проба не видела.
    Bound,
    /// Соседний объём по полному расчёту по ту же сторону границы, что и она.
    Neighbour,
    /// У пробы нет данных: стакан, комиссия, справочник.
    NoData,
    /// Не хватило size.bisect_steps: низ найден грубее ширины уточнения (size.tolerance_pct).
    Steps,
}

/// Счётчики с прошлой записи: по границам [верх, низ]; возвраты — ещё по причинам.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static BACK: [[AtomicU64; 4]; 2] = [const { [const { AtomicU64::new(0) }; 4] }; 2];
/// Подборы с отказом посреди отрезка по видам (kind).
static GAPS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static SEARCHES: AtomicU64 = AtomicU64::new(0);
static SAVED: AtomicU64 = AtomicU64::new(0);
static EXTRA: AtomicU64 = AtomicU64::new(0);

static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static EVERY: Minute = Minute::new();

/// Срок минутной записи; здесь — когда (секунд от START) писать.
pub(super) struct Minute(AtomicU64);

impl Minute {
    pub(super) const fn new() -> Self {
        Self(AtomicU64::new(EVERY_S))
    }

    /// Прошла ли минута: сколько секунд с прошлой записи. Да получает один вызывающий. Ошибок нет.
    pub(super) fn due(&self) -> Option<u64> {
        let now = START.elapsed().as_secs();
        let next = self.0.load(Relaxed);
        let set = |n| self.0.compare_exchange(next, n, Relaxed, Relaxed);
        let mine = now >= next && set(now + EVERY_S).is_ok();
        mine.then(|| now + EVERY_S - next)
    }
}

/// Подбор, где пробы состоялись. Принимает: первый ли раз за подбор. Ошибок нет.
pub(super) fn search(first: bool) {
    SEARCHES.fetch_add(u64::from(first), Relaxed);
}

/// Граница подтвердилась. Принимает: границу, сколько котировок DEX не понадобилось. Ошибок нет.
pub(super) fn kept(side: Side, saved: u32) {
    KEPT[side as usize].fetch_add(1, Relaxed);
    SAVED.fetch_add(u64::from(saved), Relaxed);
}

/// Возврат к прежней бисекции. Принимает: границу, причину, котировок DEX на лишний расчёт. Ошибок нет.
pub(super) fn back(side: Side, why: Why, extra: u32) {
    BACK[side as usize][why as usize].fetch_add(1, Relaxed);
    EXTRA.fetch_add(u64::from(extra), Relaxed);
}

/// Вид отказа точки: large — глубина или путь DEX, budget — бюджет, small — минимум. Допустимая — None. Ошибок нет.
fn kind<T>(r: &Result<T, Fail>) -> Option<usize> {
    match r {
        Err(Fail::TooLarge(_)) => Some(0),
        Err(Fail::OverBudget(_)) => Some(1),
        Err(Fail::TooSmall(_)) => Some(2),
        _ => None,
    }
}

/// Что делает: считает подбор, в котором среди уже посчитанных точек от наименьшего объёма до наибольшего есть отказ, — один
/// раз, по виду отказа на самом малом таком объёме. Новых расчётов нет. Принимает: расчёты, границы. Ошибок нет.
pub(super) fn gap<C: Curve>(m: &Memo<'_, C>, lo: u64, hi: u64) {
    let inside = m.map.range(lo..).take_while(|x| *x.0 < hi);
    if let Some(k) = inside.map(|x| x.1).find_map(kind) {
        GAPS[k].fetch_add(1, Relaxed);
    }
}

/// Прошла минута — запись отдельной задачей (расчёт её не ждёт). Принимает: ядро. Ошибок нет.
pub(super) fn tick(core: &Core) {
    let Some(seconds) = EVERY.due() else {
        return;
    };
    let core = core.clone();
    tokio::spawn(async move { report(&core, seconds).await });
}

async fn report(core: &Core, seconds: u64) {
    let take = |c: &AtomicU64| c.swap(0, Relaxed);
    let kept = [take(&KEPT[0]), take(&KEPT[1])];
    let back = [BACK[0].each_ref().map(take), BACK[1].each_ref().map(take)];
    let (searches, saved, extra) = (take(&SEARCHES), take(&SAVED), take(&EXTRA));
    let gaps = GAPS.each_ref().map(take);
    let returns = back.iter().flatten().sum::<u64>();
    let why =
        |b: [u64; 4]| json!({ "bound": b[0], "neighbour": b[1], "no_data": b[2], "steps": b[3] });
    let text = format!(
        "границы объёма по правилам: расчётов {searches}; подтверждено верх {}, низ {}; возвратов к прежней бисекции {returns}; \
         котировок DEX сбережено {saved}, лишних {extra}; с отказом посреди отрезка {}",
        kept[0],
        kept[1],
        gaps.iter().sum::<u64>()
    );
    let data = json!({
        "seconds": seconds,
        "searches": searches,
        "kept_top": kept[0],
        "kept_low": kept[1],
        "back_top": why(back[0]),
        "back_low": why(back[1]),
        "quotes_saved": saved,
        "quotes_extra": extra,
        "gaps": json!({ "large": gaps[0], "budget": gaps[1], "small": gaps[2] }),
    });
    let deps = &core.inner.deps;
    deps.log(Level::Info, "size.bounds_by_rules", None, text, Some(data))
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gap_is_named_by_the_kind_of_the_point() {
        let text = || "текст".to_string();
        assert_eq!(kind::<()>(&Ok(())), None);
        assert_eq!(kind::<()>(&Err(Fail::TooLarge(text()))), Some(0));
        assert_eq!(kind::<()>(&Err(Fail::OverBudget(text()))), Some(1));
        assert_eq!(kind::<()>(&Err(Fail::TooSmall(text()))), Some(2));
    }
}
