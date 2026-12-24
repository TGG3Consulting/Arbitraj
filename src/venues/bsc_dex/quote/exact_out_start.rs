//! Файл: venues/bsc_dex/quote/exact_out_start.rs
//! Что делает: решение 620 (К9) — старт подбора входа (exact_out_search.rs): вход, на котором пул отдаёт хоть что-то. Отказ бывает
//! и на слишком малом входе (Curve crypto, Shell, Fluid, Liquidity Book), и на слишком большом; ноль — только на малом. Поэтому:
//! - вход ищется от нужного выхода в обе стороны, вверх и вниз по очереди, шагами в 1024 раза;
//! - после нуля вниз не ходим; отказ выше нуля — верхний край пула, вход с выходом — между ними;
//! - окно пула уже шага — ещё проходы со сдвигом на половину и четверти порядка шага.
//!
//! Кто вызывает: quote/exact_out_search.rs (solve). От чего зависит: нет. Настройки: нет (предел расчётов держит `at`).

use alloy_primitives::U256;

/// Прямой расчёт: Err — предел вызовов исчерпан; Ok(None) — отказ пула.
type Paid = Result<Option<U256>, ()>;

/// Точка старта (см. шапку). Принимает: нужный выход, прямой расчёт. Возвращает: (вход, выход > 0); None — такого входа не
/// нашлось. Ошибки: Err(()) — предел вызовов исчерпан.
pub(super) fn find(want: U256, mut at: impl FnMut(U256) -> Paid) -> Result<Option<(U256, U256)>, ()> {
    let (k, top) = (U256::from(1024), U256::ONE << 128);
    for shift in [1u16, 32, 6, 181] {
        let first = want.saturating_mul(U256::from(shift));
        let (mut x, mut up, mut down, mut rising) = (first, first, first, false);
        let (mut zero, mut refused) = (None, Vec::new());
        loop {
            match at(x)? {
                Some(v) if !v.is_zero() => return Ok(Some((x, v))),
                Some(_) => zero = zero.max(Some(x)),
                None => refused.push(x),
            }
            if let Some(z) = zero
                && let Some(b) = refused.iter().copied().filter(|b| *b > z).min()
            {
                return inside(z, b, at);
            }
            let falls = zero.is_none() && down > U256::ONE;
            rising = up < top && !(rising && falls);
            x = if rising {
                up = up.saturating_mul(k);
                up
            } else if falls {
                down = (down / k).max(U256::ONE);
                down
            } else {
                break;
            };
        }
    }
    Ok(None)
}

/// Вход с выходом между нулём на `a` и отказом на `b` > `a`. Как find.
fn inside(mut a: U256, mut b: U256, mut at: impl FnMut(U256) -> Paid) -> Result<Option<(U256, U256)>, ()> {
    while b - a > U256::ONE {
        let m = between(a, b);
        match at(m)? {
            Some(v) if !v.is_zero() => return Ok(Some((m, v))),
            Some(_) => a = m,
            None => b = m,
        }
    }
    Ok(None)
}

/// Вход между `a` > 0 и `b` > `a`: середина по порядку величины, а когда порядки соседние — обычная. Ошибок нет.
fn between(a: U256, b: U256) -> U256 {
    match (b.bit_len() - a.bit_len()) / 2 {
        0 => a + (b - a) / U256::from(2),
        n => a << n,
    }
}
