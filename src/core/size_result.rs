//! Файл: core/size_result.rs
//! Что делает: итог подбора объёма (решение 66): SizeChoice — сводка для журнала и «Кандидатов», Found — лучшая точка,
//! сводка и признаки хода (ранний выход 337, мягкий срок 345, сдвиг порогом % 342). Вынесено из size.rs без изменений
//! (решение 601: файл перерос 200 строк); имена size::SizeChoice и size::Found остаются (реэкспорт).
//! Кто вызывает: через core/size.rs — size_search.rs (заполняет), profit.rs, cycle_plan.rs, precheck_*.rs, тесты.
//! От чего зависит: core/size.rs (Point), rust_decimal, serde.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::Serialize;

use super::size::Point;

/// Итог подбора — для журнала и «Кандидатов».
#[derive(Debug, Clone, Serialize)]
pub struct SizeChoice {
    /// Найденный объём и его прибыль.
    pub qty: Decimal,
    pub profit: Decimal,
    /// Наименьший допустимый объём (минимумы площадок) и наибольший (вложение ≤ бюджета, глубина).
    pub min_qty: Decimal,
    pub max_qty: Decimal,
    pub budget: Decimal,
    /// Прибыль на наибольшем объёме («на бюджете»).
    pub at_budget_profit: Decimal,
    /// Граница бюджета найдена точно (до шага) — иначе не хватило size.bisect_steps, взята безопасная сторона.
    pub max_exact: bool,
    /// Сколько объёмов посчитано.
    pub evals: u32,
    /// Сколько локальных максимумов уточнялось.
    pub peaks: u32,
    /// Поиск остановлен пределом size.max_evals — взят лучший из посчитанных.
    pub capped: bool,
    /// Почему этот объём лучший — человеческим текстом (заполняет profit.rs).
    pub why: String,
    /// Решение 407 (t192): объём урезан симуляцией продажи до покупки (решение 380) — настоящая причина ограничения
    /// (ставит core/precheck_dex_cut.rs mark); None — не урезался.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presell_cut: Option<String>,
}

/// Итог поиска: лучшая точка и сводка.
#[derive(Debug, Clone)]
pub struct Found<T> {
    pub best: Point<T>,
    pub choice: SizeChoice,
    /// Решение 337: подбор остановлен ранним выходом (лучшая прибыль ниже Params.early_floor) — уточнения не было.
    pub early: bool,
    /// Решение 345: подбор остановлен мягким сроком size.soft_deadline_pct — итог из посчитанных (среди них есть
    /// проходящий оба порога).
    pub late: bool,
    /// Решение 342: лучший по USDT объём не проходит порог % — итог сдвинут к объёму, проходящему его.
    pub pct_moved: bool,
    /// Ревью t159 Н2: при сдвиге порогом % — ближайший меньший посчитанный объём, проходящий оба порога (один пересчёт
    /// финальной котировкой, если на выбранном она не прошла порог %). None — нет такого или сдвига не было. В куче:
    /// Found лежит в будущем profit::decide через финальную котировку — второй расчёт по значению раздул бы его кадр
    /// (tests/core_dry_mode.rs precheck_replans_live — предел стека).
    pub fallback: Option<Box<Point<T>>>,
}
