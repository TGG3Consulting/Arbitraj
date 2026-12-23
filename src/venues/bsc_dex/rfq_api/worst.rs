//! Худшие суммы котировки Swaap по guaranteed_price ответа (В3 критики 23.12.2026): docs.swaap.xyz — «will be met or
//! revert», то есть контракт сам не исполнит обмен хуже. Свой допуск от симуляции контракт не знает, поэтому порог
//! сделки сверяется только с этой ценой.
//! К какой стороне относится цена (выход за единицу входа или наоборот), документация не говорит. Это решает
//! expected_price: он должен совпасть с ценой симуляции в пределах swaap.tolerance в одном из двух видов; не совпал ни в
//! одном — отказ, совпал в обоих (цена около 1) — берётся худший. В выбранном виде guaranteed_price не может быть лучше
//! expected_price: такой ответ прочитан неверно, настоящий предел контракта может быть ниже порога — отказ (В10
//! критики). Запись живого ответа — R5 (Г8).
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
/// выхода), точный ли выход. Ошибки: вид цены не опознан, гарантированная цена лучше ожидаемой, сумма вне Decimal.
pub(super) fn bounds(
    q: Quoted,
    tolerance: Decimal,
    (spent, net): (U256, U256),
    (di, dout): (u8, u8),
    by_target: bool,
) -> Result<(U256, U256), &'static str> {
    const SUM: &str = "суммы котировки вне Decimal";
    let human = |v, d| num::to_decimal(v, d).filter(|x| *x > Decimal::ZERO).ok_or(SUM);
    let (input, output) = (human(spent, di)?, human(net, dout)?);
    let price = output.checked_div(input).filter(|p| *p > Decimal::ZERO).ok_or(SUM)?;
    let flip = |x: Decimal| Decimal::ONE.checked_div(x);
    // Выход за единицу входа в обоих прочтениях цены: (ожидаемый, гарантированный).
    let views = [Some((q.expected, q.guaranteed)), flip(q.expected).zip(flip(q.guaranteed))];
    let near = |e: Decimal| e.checked_div(price).is_some_and(|r| (r - Decimal::ONE).abs() <= tolerance);
    let read: Vec<_> = views.into_iter().flatten().filter(|(e, _)| near(*e)).collect();
    if read.is_empty() {
        return Err("expected_price не сходится с симуляцией — guaranteed_price не к чему отнести");
    }
    let worst = read.into_iter().filter(|(e, g)| g <= e).map(|(_, g)| g).min();
    let worst = worst.ok_or("guaranteed_price лучше expected_price — предел контракта не понят")?.min(price);
    let units = |v: Option<Decimal>, d| v.and_then(|x| num::to_units(x, d)).ok_or(SUM);
    if by_target {
        let debit = units(output.checked_div(worst), di)?.saturating_add(U256::ONE);
        Ok((debit.max(spent), net))
    } else {
        Ok((spent, units(input.checked_mul(worst), dout)?.min(net)))
    }
}
