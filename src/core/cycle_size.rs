//! Файл: core/cycle_size.rs
//! Что делает: параметры общего поиска объёма (size_search.rs) для входа цикла DEX ↔ DEX (решение 124). Вынесено из
//! cycle_plan.rs без изменений (решение 601: файл перерос 200 строк).
//! Кто вызывает: core/cycle_plan.rs (plan_as).
//! От чего зависит: core/{size, size_par, size_early, size_extra}.rs, settings.
//! Настройки: size.bisect_steps, size.grid_points, size.refine_steps, size.tolerance_pct, size.max_evals;
//! необязательные — size.parallel_points, size.bisect_probes (336), size.early_exit_margin_usd (337),
//! size.early_check_steps (600), size.pool_breaks_max (344).

use rust_decimal::Decimal;

use crate::settings::read::At;
use crate::settings::store::Store;

use super::size::Params;

/// Что делает: параметры подбора входа. Принимает: настройки, потолок входа в USD-монете сети и шаг в базе, курс базы
/// (> 0), порог dex_dex.min_profit_usd, пределы кредиторов займа (решение 603: на пределе дешёвого комиссия растёт
/// скачком — излом входа, считаются он и следующий шаг; режим кошелька — пусто). Возвращает: Params. Ошибки: текст — не задана настройка size.*.
pub fn params(
    s: &Store,
    (cap, step): (Decimal, Decimal),
    base_usdt: Decimal,
    min_usd: Decimal,
    limits: Vec<Decimal>,
) -> Result<Params, String> {
    let int = |n: &str| -> Result<u32, String> {
        let x = s.integer(n, At::default()).map_err(|e| e.message)?;
        u32::try_from(x).map_err(|_| format!("{n} = {x}: вне пределов"))
    };
    // Решение 336: параллельные точки и пробы границ — те же необязательные size.*, что у кандидатов.
    let (par_points, bisect_probes, par_blocked) = super::size_par::par_settings(s)?;
    Ok(Params {
        step,
        budget: cap,
        guess: cap / base_usdt,
        buy_breaks: limits,
        sell_breaks: Vec::new(),
        bisect_steps: int("size.bisect_steps")?,
        grid_points: int("size.grid_points")?,
        refine_steps: int("size.refine_steps")?,
        max_evals: int("size.max_evals")?,
        tolerance_pct: s
            .decimal("size.tolerance_pct", At::default())
            .map_err(|e| e.message)?,
        par_points,
        bisect_probes,
        // Решение 337: пол раннего выхода — порог dex_dex.min_profit_usd минус size.early_exit_margin_usd.
        early_floor: super::size_early::floor(s, min_usd),
        // Ревью t157 Б2: у цикла план строится прямо из точки подбора (финальной котировки нет) — без повторного
        // использования допуска пулов: точка цикла всегда по полному допуску (gateway/calc_share.rs).
        reuse: false,
        par_blocked,
        // Задача t159 (ревью t159 Н7): у цикла порога % нет (342 неприменимо); участков 343 нет — бирж нет, вложение =
        // вход × курс (монотонно), «слишком большой» — шаг пути не исполним целиком (cycle_curve.rs): путь цикла один,
        // вход каждого шага не убывает с входом цикла ⇒ нехватка ёмкости шага монотонна, бисекция точна (иные причины
        // NoRoute у адаптера тоже идут в TooLarge — их монотонность не доказана, docs/TASKS.md); мягкого срока 345
        // нет — у плана цикла нет внешнего общего срока (cycle_watch.rs); изломы 344 — первого пула (cycle_curve.rs
        // breaks). Шаги перед ранним выходом 337 — решение 600.
        ext: super::size_extra::Extra::cycle(s, min_usd),
    })
}
