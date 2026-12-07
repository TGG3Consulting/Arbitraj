//! Файл: venues/bsc_dex/check/quoter_shallow.rs
//! Что делает: аудит 28.11.2026, п. 3 — сумма сверки МЕЛКОЙ стороны пула (решение 393) по состоянию на блоке сверки H.
//! check/quoter_amount.rs выбирает её по памяти пула: наибольшая из ряда check.probe_usdt, /2, /4, …, которую сторона
//! пропускает целиком (quote/side_fit.rs side) — то есть сумма почти у края прочитанной карты тиков (бинов). Сверка же
//! считает нашу математику по пулу, прочитанному заново на H (check/quoter_block.rs). Цена сдвинулась между памятью и
//! H — та же сумма выходит за карту: «у пула не хватает ликвидности на сумму сверки (расчёт вышел за прочитанную карту
//! тиков (бинов))» (живой Base 28.11.2026: pancakeswap-v3-base, uniswap-v3-base, dex.quoter). Здесь тот же ряд — от
//! выбранной суммы вниз — заново по свежему состоянию на H; квотер зовётся на ту же сумму на том же H.
//! Глубокая сторона не меняется (её сумма — глубина в полосе dex.depth_band_pct, не край карты).
//! Кто вызывает: check/quoter_verify.rs (verify — после чтения пула на H).
//! От чего зависит: quote/side_fit.rs (side, min_units), quote/brokerbot_size.rs (one), quote/emptiness.rs (short), check/quoter_amount.rs (Amount), num.rs.
//! Настройки: через side_fit — dex.quoter_max_diff_pct (наименьший выход).

use alloy_primitives::U256;

use crate::core::types::Side;

use super::super::ctx::Ctx;
use super::super::num;
use super::super::pools::registry::Entry;
use super::super::quote::{brokerbot_size, emptiness, side_fit};
use super::quoter_amount::Amount;

/// Сумма мелкой стороны на H (см. шапку). Принимает: окружение, пул на H, сторону, сумму во встречном токене (выбрана по
/// памяти), сумму с описанием. Возвращает: (сумма во встречном токене, описание) — у глубокой стороны без изменений; у
/// мелкой — наибольшая из ряда `amount`, `amount`/2, … (не больше взятого пулом), которую сторона на H пропускает
/// целиком. Ошибки (текст): ни одна доля не проходит на H — причина класса «не хватает ликвидности» (quote/emptiness.rs);
/// не задана dex.quoter_max_diff_pct.
pub fn at_head(
    ctx: &Ctx,
    fresh: &Entry,
    side: Side,
    amount: U256,
    a: Amount,
) -> Result<(U256, Amount), String> {
    if !a.shallow {
        return Ok((amount, a));
    }
    let min = side_fit::min_units(ctx).map_err(|e| e.message)?;
    // Тот же выбор, что у суммы по памяти (quote/side_fit.rs side_usd): ряд долей, у Aktionariat — одна целая акция.
    let got = side_fit::side(ctx, fresh, side, amount, min)
        .or_else(|| brokerbot_size::one(fresh, side, amount));
    match got {
        Some(x) if x == amount => Ok((amount, a)),
        Some(x) => Ok((x, scaled(a, x, amount))),
        None => Err(emptiness::short(
            "мелкая сторона на блоке сверки не пропускает целиком ни сумму пробы, ни её долю 1/2, 1/4, … (решение 393)",
        )),
    }
}

/// Сумма в USDT пропорцией (курс тот же, что у суммы по памяти) и пометка в описании. Принимает: сумму, новую и
/// прежнюю суммы во встречном токене. Ошибок нет: не переводится в число — сумма USDT прежняя, пометка та же.
fn scaled(a: Amount, x: U256, was: U256) -> Amount {
    let usd = match (num::to_decimal(x, 0), num::to_decimal(was, 0)) {
        (Some(xn), Some(wn)) if !wn.is_zero() => a.usd * (xn / wn),
        _ => a.usd,
    };
    Amount {
        usd,
        source: format!(
            "{}; на блоке сверки сторона пропускает целиком {} из {} единиц встречного токена",
            a.source, x, was
        ),
        ..a
    }
}
