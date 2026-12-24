//! Файл: gateway/rate_bound.rs
//! Что делает: решение 372 — стык «верх курса стороны DEX без котировок» для отсева кандидата по доказанной границе
//! прибыли (core/sieve.rs). Площадка DEX отдаёт строгий верх средней цены обмена монеты по ВСЕМ пулам, которыми её
//! котировка может пройти (лемма 3 проекта docs/notes/t162-proven-sieve-2026-11-17.md, раздел 2): продажа — не больше
//! ρ USDT за монету на любом объёме, покупка — не больше ρ монет за USDT. Котировок нет — только состояния пулов в
//! памяти адаптера. Метод не действует (NotApplicable с причиной) — ядро кандидата НЕ отсекает и считает, как раньше.
//! Решение 602: UpperAsk / UpperLine — прямые доказанного верха прибыли по снимку стороны DEX (gateway/frozen.rs upper).
//! Здесь же — счётчики отсева циклов DEX ↔ DEX и его контроля (решение 385; адаптер считает, ядро пишет их в сводку
//! dex.quote_count).
//! Кто вызывает: contract.rs (Venue::rate_bound), venues/bsc_dex/quote/bound.rs, core/sieve_side.rs, core/quote_count_log.rs.
//! Решение 632: without_empty — верх без пустых пулов (core/sieve_trim.rs, size_live.rs).
//! От чего зависит: rust_decimal, tokio (область задачи).
//! Настройки: нет.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};

use rust_decimal::Decimal;

use crate::core::types::PoolRef;

tokio::task_local! { static NO_EMPTY: (); }

/// Что делает: решение 632 — запросы верха курса внутри `work` считаются без пулов, которые доказанно ничего не отдают.
/// Вне этой области ответ прежний. Принимает: работу. Возвращает: её итог. Ошибок нет.
pub async fn without_empty<F: Future>(work: F) -> F::Output {
    NO_EMPTY.scope((), work).await
}

/// Просит ли вызывающий верх без пустых пулов (without_empty). Ошибок нет.
pub fn no_empty() -> bool {
    NO_EMPTY.try_with(|_| ()).is_ok()
}

/// Строгий верх курса стороны DEX по монете.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DexBound {
    /// Продажа: USDT за 1 монету; покупка: монет за 1 USDT (в целых единицах монет, decimals учтены). Округлён вверх.
    pub rho: Decimal,
    /// Сколько пулов вошло в набор (для пояснения отсева).
    pub pools: usize,
    /// Наибольшее число хопов маршрута, по которому посчитан верх.
    pub hops: usize,
    /// Решение 602: наименьший газ одного обмена пула монеты, монет газа сети (замер пробы × известная цена газа без
    /// надбавки); 0 — не выводится (Р4 критики: не все пулы монеты из белого списка, пул без замера, монета — сама
    /// газовая). Газ любого маршрута не меньше его.
    pub gas: Decimal,
    /// Виды пулов набора («v2», «v3», …) — по ним решается, проверен ли верх записью (core/size_bound_rec.rs). Газ и виды
    /// считаются только при заданной size.bound_mode; иначе — 0 и пусто.
    pub kinds: Vec<&'static str>,
}

/// Итог запроса верха курса.
#[derive(Debug, Clone, PartialEq)]
pub enum RateBound {
    /// Верх есть — отсев действует.
    Bound(DexBound),
    /// Метод не действует: класс причины (ключ счётчика сводки) и текст.
    NotApplicable { class: &'static str, why: String },
}

/// Решение 602: запрос прямой верха прибыли стороны DEX по снимку (gateway/frozen.rs FrozenQuote::upper).
#[derive(Debug, Clone, PartialEq)]
pub struct UpperAsk {
    /// Где прямая должна быть тесной, монет; None — первая прямая: верх курса ρ.
    pub at: Option<Decimal>,
    /// Множитель суммы стороны (0…1).
    pub k: Decimal,
    /// Курс монеты газа сети в валюте сети — не выше курса расчёта; 0 — газ не вычитать.
    pub gas_price: Decimal,
    /// Нужное значение прямой в `at` (не выше — достаточно) и точность подбора.
    pub want: Decimal,
    pub tol: Decimal,
}

impl UpperAsk {
    /// Запрос первой прямой (ρ и наименьший газ). Принимает: низ курса монеты газа. Ошибок нет.
    pub fn first(gas_price: Decimal) -> Self {
        let zero = Decimal::ZERO;
        Self {
            at: None,
            k: Decimal::ONE,
            gas_price,
            want: zero,
            tol: zero,
        }
    }
}

/// Решение 602: прямая. at = None: slope — верх курса ρ (как DexBound.rho), add = −(наименьший газ обмена); иначе —
/// продажа: k·выручка − газ ≤ slope·x + add; покупка: −k·вложение − газ ≤ slope·x + add (slope ≤ 0).
#[derive(Debug, Clone, PartialEq)]
pub struct UpperLine {
    pub slope: Decimal,
    pub add: Decimal,
    /// Пулы набора и их виды («v2», «v3», …): вид маршрута посчитанной точки — для счётчиков сверки.
    pub pools: Vec<(PoolRef, &'static str)>,
    /// Снимок графа без сохранённых путей (venues/bsc_dex/frozen.rs): расчёт на нём занижен — сверка слабее.
    pub partial: bool,
}

/// Виды без повторов. Ошибок нет.
pub fn kinds_of(pools: &[(PoolRef, &'static str)]) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = pools.iter().map(|p| p.1).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Прямая или «метод не действует»: класс (ключ счётчика) и причина.
pub type UpperReply = Result<UpperLine, (&'static str, String)>;

impl RateBound {
    /// Что делает: «метод не действует» с классом и текстом. Ошибок нет.
    pub fn na(class: &'static str, why: impl Into<String>) -> RateBound {
        RateBound::NotApplicable {
            class,
            why: why.into(),
        }
    }
}

/// Счётчики отсева циклов DEX ↔ DEX с запуска: [проверено верхом, отсечено (ρ цикла < 1), метод не действует,
/// взято в контрольный полный счёт (решение 385; входит в «отсечено»), записано нарушений доказательства (решение 385,
/// одно на путь), путь исключён из отсева контролем (решение 385; не входит в «метод не действует»)].
static CYCLES: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Что делает: отмечает итог проверки цикла. Принимает: 0 — проверен и пропущен в расчёт, 1 — отсечён, 2 — метод не
/// действует, 3 — отсечённый взят в контрольный полный счёт, 4 — нарушение записано в журнал, 5 — путь исключён из
/// отсева (нарушение на нём уже записано). Ошибок нет (иной индекс игнорируется).
pub fn cycle_count(kind: usize) {
    if let Some(c) = CYCLES.get(kind) {
        c.fetch_add(1, Ordering::Relaxed);
    }
}

/// Счётчики циклов с запуска (см. CYCLES). Ошибок нет.
pub fn cycle_counts() -> [u64; 6] {
    std::array::from_fn(|i| CYCLES[i].load(Ordering::Relaxed))
}
