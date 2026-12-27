//! Файл: venues/bsc_dex/exec/executor/delta_fee.rs
//! Что делает: решение 699 — комиссия шага V2 исполнителя у пары DeltaSwap. Пару меняет любой контракт (DeltaSwapPair.sol swap
//! L246-L281, Sourcify 1/0x5fbe219e88f6c6f214ce6f5b1fcaa0294f31ae1b: проверок вызывающего нет, особая ставка — только у gammaPool),
//! подпись swap и getReserves — как у V2, поэтому шаг V2 принятого исполнителя подходит без нового контракта. Отличие одно —
//! ставка: 0 или dsFee, смотря по ликвидности обмена (calcTradingFee L118-L124). Меньше настоящей — пара откатит «K», больше —
//! недобор выхода. Ставка шага — та же, что у котировки (math/deltaswap.rs rate) на сумме этого шага.
//! Сумма первого шага — из поручения; следующего — прямой расчёт предыдущих пулов доли в памяти (шаг берёт весь остаток).
//! Порог 0 (Ethereum) — ставка от суммы не зависит, расчёта нет. Запросов к узлу нет.
//! Кто вызывает: exec/executor/call.rs (build), exec/executor/entry.rs (top — вызов без суммы).
//! От чего зависит: math/deltaswap.rs, quote/pool_quote.rs, exec/chain.rs (Step), core/types (DeltaFee).
//! Настройки: нет.

use alloy_primitives::{Address, U256};

use crate::core::types::PoolState;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::ctx::Ctx;
use super::super::super::math::deltaswap;
use super::super::super::pools::family_variant::Variant;
use super::super::super::pools::registry::Entry;
use super::super::super::quote::pool_quote;
use super::super::chain::Step;

/// Пипсов (1e-6) в одной единице ставки пары (1/1000).
const PER_UNIT: u32 = 1000;

/// Пара DeltaSwap. Ошибок нет.
pub fn on(e: &Entry) -> bool {
    e.family.variant == Variant::DeltaSwap
}

/// Наибольшая ставка пары в пипсах — для вызова без суммы: обмен с ней пара не откатит. Ошибки: NoRoute — состояние не прочитано.
pub fn top(ctx: &Ctx, e: &Entry) -> GatewayResult<u32> {
    match &e.pool.state {
        PoolState::DeltaSwap { fee, .. } => Ok(u32::from(fee.rate) * PER_UNIT),
        _ => Err(ctx.err(ErrorCode::NoRoute, "DeltaSwap: состояние пары не прочитано — шаг не строится")),
    }
}

/// Ставка пары на сумме `amount`, пипсы. Ошибки: NoRoute — состояние не прочитано или сумма слишком мала для пары.
pub fn at(ctx: &Ctx, e: &Entry, token_in: Address, amount: U256) -> GatewayResult<u32> {
    let PoolState::DeltaSwap { reserve0, reserve1, fee } = &e.pool.state else {
        return top(ctx, e);
    };
    if fee.threshold == 0 {
        return top(ctx, e);
    }
    let (rin, rout) = if token_in == e.pool.token0 { (*reserve0, *reserve1) } else { (*reserve1, *reserve0) };
    deltaswap::rate(fee, rin, rout, amount)
        .map(|r| u32::from(r) * PER_UNIT)
        .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "DeltaSwap: объём не даёт торгуемую ликвидность"))
}

/// Ставка шага `i` доли, пипсы. Принимает: окружение, шаги доли, номер шага. Ошибки: NoRoute (см. at), расчёт предыдущего пула.
pub fn step(ctx: &Ctx, leg: &[Step], i: usize) -> GatewayResult<u32> {
    let s = &leg[i];
    if matches!(&s.entry.pool.state, PoolState::DeltaSwap { fee, .. } if fee.threshold == 0) {
        return top(ctx, &s.entry);
    }
    let mut amount = leg[0].order.amount_in;
    for p in &leg[..i] {
        amount = pool_quote::swap(ctx, &p.entry, p.order.token_in, true, amount)?.amount_out;
    }
    at(ctx, &s.entry, s.order.token_in, amount)
}
