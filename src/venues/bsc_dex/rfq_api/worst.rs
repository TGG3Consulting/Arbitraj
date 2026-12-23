//! Худшие суммы котировки Swaap по guaranteed_price ответа (В3 критики 23.12.2026): docs.swaap.xyz — «will be met or
//! revert», то есть контракт сам не исполнит обмен хуже. Свой допуск от симуляции контракт не знает, поэтому порог
//! сделки сверяется только с этой ценой.
//! К какой стороне относится цена (выход за единицу входа или наоборот), документация не говорит. Это решает
//! expected_price: он должен совпасть с ценой симуляции в пределах swaap.tolerance в одном из двух видов; не совпал ни в
//! одном — отказ, совпал в обоих (цена около 1) — берётся худший. Запись живого ответа — R5 (Г8).
//! Кто вызывает: rfq_api/firm.rs. От чего зависит: num.rs. Настройки: нет (допуск передаёт firm.rs).
use crate::venues::bsc_dex::num;
use alloy_primitives::U256;
use rust_decimal::Decimal;

/// Цены ответа /v1/rfq/quote.
#[derive(Clone, Copy, Debug)]
pub(super) struct Quoted {
    pub(super) expected: Decimal,
    pub(super) guaranteed: Decimal,
}

/// Что делает: худшие (дебет, выход). Принимает: цены ответа, допуск, (дебет, выход) симуляции, decimals (входа,
/// выхода), точный ли выход. Возвращает: None — вид цены не опознан или сумма вне Decimal.
pub(super) fn bounds(
    q: Quoted,
    tolerance: Decimal,
    (spent, net): (U256, U256),
    (di, dout): (u8, u8),
    by_target: bool,
) -> Option<(U256, U256)> {
    let (input, output) = (num::to_decimal(spent, di)?, num::to_decimal(net, dout)?);
    let price = output.checked_div(input).filter(|p| *p > Decimal::ZERO)?;
    let flip = |x: Decimal| Decimal::ONE.checked_div(x);
    // Выход за единицу входа в обоих прочтениях цены: (ожидаемый, гарантированный).
    let views = [(Some(q.expected), Some(q.guaranteed)), (flip(q.expected), flip(q.guaranteed))];
    let near = |e: Decimal| e.checked_div(price).is_some_and(|r| (r - Decimal::ONE).abs() <= tolerance);
    let worst = views
        .into_iter()
        .filter_map(|(e, g)| g.filter(|_| e.is_some_and(near)))
        .min()?
        .min(price);
    if by_target {
        let debit = num::to_units(output.checked_div(worst)?, di)?.checked_add(U256::ONE)?;
        Some((debit.max(spent), net))
    } else {
        Some((spent, num::to_units(input.checked_mul(worst)?, dout)?.min(net)))
    }
}
