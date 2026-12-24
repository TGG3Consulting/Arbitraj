//! Файл: tests/exact_out_fit_common/mod.rs
//! Что делает: общая проверка подбора входа под точный выход (quote/exact_out_fit.rs fit, решение 509): прямой расчёт на
//! подобранном входе даёт не меньше нужного и не больше нужного + шаг, вход не хуже записанного, расчётов — в пределах ITERS.
//! Кто вызывает: tests/bsc_dex_exact_out_fit_{509,623}.rs. От чего зависит: arb::venues::bsc_dex::quote::exact_out_fit.

use std::cell::Cell;

use alloy_primitives::U256;

use arb::venues::bsc_dex::quote::exact_out_fit::fit;

/// Предел прямых расчётов в тесте (значение настройки dex.exact_out_fit_max_iters для проверки).
const ITERS: usize = 64;

/// Подбор и проверки (см. шапку). Возвращает число прямых расчётов.
pub fn check(label: &str, recorded_in: U256, want: U256, f: &dyn Fn(U256) -> Option<U256>) -> usize {
    let calls = Cell::new(0usize);
    let pay = |x: U256| {
        calls.set(calls.get() + 1);
        f(x)
    };
    let (x, y) = fit(want, ITERS, pay).unwrap_or_else(|| panic!("{label}: вход не подобран"));
    assert!(calls.get() <= ITERS, "{label}: {} расчётов", calls.get());
    assert_eq!(f(x), Some(y), "{label}: выход — факт прямого расчёта");
    assert!(y >= want, "{label}: выход {y} < {want}");
    // Выход на подобранном входе — нужный ±1 единица шага входа: перебор не больше, чем даёт одна единица входа (у
    // стабильных кривых выход по входу немонотонен на 1–2 wei — решение 304, поэтому «x − 1 мало» не требуется).
    let unit = f(x).zip(f(x - U256::ONE)).map_or(U256::ZERO, |(a, b)| a.saturating_sub(b));
    assert!(y - want <= unit.max(U256::ONE), "{label}: выход {y} больше нужного {want} больше чем на шаг {unit}");
    // Не хуже записанного входа: выход не больше выхода на записанном входе + шаг (вход может отличаться внутри «плато»
    // одинакового выхода, если предел расчётов кончился до его края).
    let at_rec = f(recorded_in).unwrap_or_default();
    assert!(x <= recorded_in || y <= at_rec + unit.max(U256::ONE), "{label}: вход {x} хуже записанного {recorded_in}");
    calls.get()
}
