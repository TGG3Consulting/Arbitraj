//! Файл: core/size_early.rs
//! Что делает: решение 337 (задача t157) — ранний выход подбора объёма (решение 66). Если уже по точкам границ и
//! сетки (и ещё раз — после изломов стакана) лучшая посчитанная прибыль ниже пола «порог прибыли − запас
//! size.early_exit_margin_usd», уточнение пиков не считается, а вызывающий отклоняет кандидата без финальной котировки.
//! Когда прибыльная сделка может потеряться (точное условие, docs/notes/t157-cpu-parallel-2026-11-16.md п. 2б):
//! точка, которую нашли бы изломы или уточнение, выше лучшей посчитанной больше чем на запас и не ниже порога; или
//! финальная котировка (решение 95) лучше своей математики больше чем на запас. Монотонности прибыли от объёма код не
//! гарантирует (умный маршрут, решение 66), поэтому запас — настройка, а не доказательство.
//! Не задана size.early_exit_margin_usd — пола нет, подбор как до 337.
//! Решение 600 (владелец 19.12, t159): size.early_check_steps = K — до выхода считаются и изломы, затем не больше K
//! шагов тернарного поиска между соседями лучшей точки, и только потом решение (check). Сетка узкий пик не видит
//! (тонкий пул, цикл DEX ↔ DEX): без K такая сделка терялась. Не задана — как до 600; без запаса ничего не меняет.
//! Одна функция у биржевых направлений и у цикла.
//! Кто вызывает: core/size_search.rs (check), size_points.rs (below), core/profit.rs и core/cycle_plan.rs (floor, reason).
//! От чего зависит: core/size_memo.rs, core/size.rs, core/size_refine.rs, core/size_par.rs, settings.
//! Настройки: size.early_exit_margin_usd, size.early_check_steps (вся система; необязательные).

use rust_decimal::Decimal;

use crate::settings::read::At;
use crate::settings::store::Store;

use super::size::{Curve, Fail, Params};
use super::size_memo::Memo;

/// Имя настройки запаса.
pub const MARGIN: &str = "size.early_exit_margin_usd";
/// Имя настройки числа шагов проверки перед выходом (решение 600).
pub const STEPS: &str = "size.early_check_steps";

/// Что делает: запас раннего выхода. Принимает: настройки. Возвращает: значение; None — не задана или неверна
/// (ранний выход выключен). Ошибок нет.
pub fn margin(s: &Store) -> Option<Decimal> {
    s.decimal(MARGIN, At::default())
        .ok()
        .filter(|m| !m.is_sign_negative())
}

/// Что делает: решение 600 — шагов проверки вокруг лучшей точки перед выходом. Принимает: настройки. Возвращает: K;
/// None — не задана или неверна (выход сразу после сетки, как до 600). Ошибок нет.
pub fn steps(s: &Store) -> Option<u32> {
    let k = s.integer(STEPS, At::default()).ok()?;
    u32::try_from(k).ok().filter(|k| *k > 0)
}

/// Что делает: пол раннего выхода. Принимает: настройки, порог прибыли (USDT). Возвращает: порог − запас; None —
/// запас не задан. Ошибок нет.
pub fn floor(s: &Store, min_usd: Decimal) -> Option<Decimal> {
    margin(s).map(|m| min_usd - m)
}

/// Что делает: лучшая посчитанная точка ниже пола. Принимает: расчёты, пол. Возвращает: true — выходить; нет
/// посчитанных точек или пола — false (обычный ход подбора). Ошибок нет.
pub fn below<C: Curve>(m: &Memo<'_, C>, floor: Option<Decimal>) -> bool {
    match (floor, m.best()) {
        (Some(f), Some(b)) => b.profit < f,
        _ => false,
    }
}

/// Что делает: выходить ли до уточнения (после всех точек подбора). Решение 600: при K — сначала не больше K шагов
/// тернарного поиска между соседними точками вокруг лучшей посчитанной (в том числе посчитанной бисекцией границ); эти
/// точки остаются в памяти и, если выхода нет, входят в список пиков. Принимает: расчёты, параметры, допустимые точки
/// по возрастанию (дополняются), ширину остановки.
/// Возвращает: true — выходить. Ошибки: Stop.
pub async fn check<C: Curve>(
    m: &mut Memo<'_, C>,
    p: &Params,
    ok: &mut Vec<(u64, Decimal)>,
    tol: u64,
) -> Result<bool, Fail> {
    if !below(m, p.early_floor) {
        return Ok(false);
    }
    let (Some(k), Some(n)) = (p.ext.check_steps, top(m)) else {
        return Ok(true);
    };
    let a = ok.iter().rev().find(|x| x.0 < n).map_or(n, |x| x.0);
    let b = ok.iter().find(|x| x.0 > n).map_or(n, |x| x.0);
    if m.par() > 1 {
        super::size_par::refine_all(m, &[(a, b)], k, tol).await?;
    } else {
        super::size_refine::refine(m, a, b, k, tol).await?;
    }
    if below(m, p.early_floor) {
        return Ok(true);
    }
    // Точки этого отрезка — в список пиков: уточнение пойдёт и вокруг найденного шагами, а не только вокруг сетки.
    let near = m.map.range(a..=b);
    ok.extend(near.filter_map(|(n, r)| Some((*n, r.as_ref().ok()?.profit))));
    ok.sort_unstable_by_key(|x| x.0);
    ok.dedup_by_key(|x| x.0);
    Ok(false)
}

/// Номер шага лучшей посчитанной точки (при равной прибыли — меньший). None — допустимых нет. Ошибок нет.
pub(super) fn top<C: Curve>(m: &Memo<'_, C>) -> Option<u64> {
    let mut best: Option<(u64, Decimal)> = None;
    for (n, r) in &m.map {
        if let Ok(p) = r
            && best.is_none_or(|b| p.profit > b.1)
        {
            best = Some((*n, p.profit));
        }
    }
    best.map(|b| b.0)
}

/// Что делает: текст отказа по раннему выходу. Принимает: настройки (запас, шаги проверки), лучшую прибыль, порог,
/// пояснение выбора, валюту сети (решение 530: прибыль и порог — в валюте сети направления). Возвращает: текст. Ошибок
/// нет.
pub fn reason(s: &Store, best: Decimal, min_usd: Decimal, why: &str, unit: &str) -> String {
    let by = match steps(s) {
        Some(k) => format!("границам, сетке, изломам и {STEPS} {k} вокруг лучшей точки"),
        None => "границам и сетке".to_string(),
    };
    format!(
        "ранний выход подбора: лучшая прибыль по {by} {} {unit} ниже порога {min_usd} с запасом {MARGIN} {} — \
         уточнение и финальная котировка не считались ({why})",
        best.round_dp(4),
        margin(s).unwrap_or_default()
    )
}
