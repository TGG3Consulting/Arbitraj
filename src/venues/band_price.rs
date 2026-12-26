//! Файл: venues/band_price.rs
//! Что делает: решение 688 — цена следующего ордера продажи после отказа биржи по нижнему пределу цены. Чистая арифметика: без
//! сети, ордеров и настроек.
//! Кто вызывает: venues/band_sell.rs, venues/<биржа>/mod.rs (Pair), тесты.
//! От чего зависит: core/sell_band_walk.rs (проход по стакану), market_cap.rs (floor).
//! Настройки: нет.

use rust_decimal::{Decimal, RoundingStrategy};

use crate::core::sell_band_walk::{best, walk};
use crate::core::types::PriceLevel;

/// Округление цены вверх до шага пары.
pub type Up = Box<dyn Fn(Decimal) -> Option<Decimal> + Send + Sync>;

/// Правила пары для подбора: берутся только после отказа.
pub struct Pair {
    /// Ордер — IOC. При FOK и прочих сроках подбора нет.
    pub ioc: bool,
    /// Цена вверх до шага пары — то же округление, что у ордера биржи; у KuCoin — не ниже уже отправленной (kucoin/band.rs).
    /// None — число слишком велико.
    pub up: Up,
    /// Шаг количества.
    pub step: Decimal,
    /// Ордер с таким количеством и ценой проходит правила пары.
    pub ok: Box<dyn Fn(Decimal, Decimal) -> bool + Send + Sync>,
}

/// IOC ли срок действия: значения настроек venue.order_time_in_force и venue.order_type у разных бирж. Ошибок нет.
pub fn is_ioc(tif: &str) -> bool {
    ["IOC", "ioc", "ImmediateOrCancel", "IMMEDIATE_OR_CANCEL"].contains(&tif)
}

/// Округление цены вверх до шага (шаг 0 — без округления); None — число слишком велико (оно приходит и из текста биржи). Ошибок нет.
pub fn tick_up(tick: Decimal) -> Up {
    Box::new(move |v| {
        if tick.is_zero() {
            return Some(v);
        }
        let n = v.checked_div(tick)?.round_dp_with_strategy(0, RoundingStrategy::AwayFromZero);
        n.checked_mul(tick).map(|p| p.normalize())
    })
}

/// Что делает: цена следующего ордера. Предел известен и выше отклонённой цены — он; иначе худшая цена свежего стакана для
/// половины объёма, четверти и так далее, пока она не станет выше отклонённой (без ордеров, количество — в `half`).
/// Принимает: правила пары, покупателей (None — свежих нет), отклонённую цену, предел, прошлую половину, количество запроса.
/// Возвращает: цену, строго выше отклонённой. Ошибки: текст, почему ордера нет.
pub fn next(
    p: &Pair,
    bids: Option<&[PriceLevel]>,
    refused: Decimal,
    floor: Option<Decimal>,
    half: &mut Decimal,
    qty: Decimal,
) -> Result<Decimal, &'static str> {
    // Предел, с которым сумма ордера не считается, — не цена: как будто числа нет.
    let known = floor.and_then(|v| (p.up)(v)).filter(|v| qty.checked_mul(*v).is_some());
    let price = match known.filter(|v| *v > refused) {
        Some(v) => v,
        None => {
            let bids = bids.ok_or("свежего стакана нет")?;
            if best(bids).is_none_or(|b| b <= refused) {
                return Err("покупателей дороже отклонённой цены нет");
            }
            loop {
                *half = super::market_cap::floor(*half / Decimal::TWO, p.step);
                if *half <= Decimal::ZERO {
                    return Err("объём меньше шага пары");
                }
                match walk(bids, *half, None).need.and_then(|v| (p.up)(v)) {
                    Some(v) if v > refused => break v,
                    _ => {}
                }
            }
        }
    };
    if let Some(bids) = bids {
        let w = walk(bids, qty, Some(price));
        let Some(avg) = w.avg() else {
            return Err("покупателей у предела нет");
        };
        // Крошка меньше минимума пары испортила бы остаток: проданное считается и по цене ордера, и по средней.
        if !(p.ok)(w.filled, price) && !(p.ok)(w.filled, avg) {
            return Err("проданное у предела не проходит правила пары (минимум или другое)");
        }
    }
    Ok(price)
}
