//! Файл: venues/bsc_dex/quote/cl_after.rs
//! Что делает: решение 622 (К22, хвост решения 393) — состояние пула CL (Uniswap V4, Infinity CL) ПОСЛЕ обмена точного
//! входа, только для пробного круга мелкого пула (quote/side_fit.rs round_trip). Считается лишь там, где оно точно:
//! крючка нет и комиссия LP постоянная (из ключа пула = lpFee состояния) — тогда между двумя обменами в пуле меняются
//! только цена, тик и ликвидность, как у V3 (Pool.sol swap v4-core и CLPool.sol infinity-core — та же ветка тика, см.
//! math/swap_cl.rs swap_final). Крючок, динамическая комиссия, виды со своей математикой (Deli, Flux) — None: круг
//! считается на текущем состоянии, как раньше. Доли и циклы это не трогает: там — quote/pool_after.rs appliable.
//! Кто вызывает: quote/side_fit.rs.
//! От чего зависит: math/swap_cl.rs, quote/pool_quote.rs (swap_fee), pools/{key, registry, family_variant}.rs.
//! Настройки: нет.

use alloy_primitives::{Address, U256};

use crate::core::types::{PoolKind, PoolState};

use super::super::math::swap_cl::{self, ClState, Version};
use super::super::pools::family_variant::Variant;
use super::super::pools::registry::Entry;
use super::pool_quote;

/// Постоянная комиссия — меньше 100 % (единицы 1e-6); 0x800000 в ключе — динамическая.
const FEE_ONE: u32 = 1_000_000;

/// Что делает: состояние пула после обмена `amount` токена `token_in`. Принимает: пул, токен входа, сумму (минимальные
/// единицы). Возвращает: None — вид не подходит (см. шапку) или обмен не исполним целиком в прочитанных тиках. Ошибок нет.
pub fn state(e: &Entry, token_in: Address, amount: U256) -> Option<PoolState> {
    let key = e.key.as_ref()?;
    let PoolState::Cl { sqrt_price_x96, tick, liquidity, protocol_fee, lp_fee } = &e.pool.state else {
        return None;
    };
    let fixed = key.hooks().is_zero() && key.fee() < FEE_ONE && key.fee() == *lp_fee;
    if !fixed || e.pool.kind != PoolKind::Cl || e.family.variant != Variant::Base {
        return None;
    }
    let zero_for_one = token_in == e.pool.token0;
    let now = ClState {
        sqrt_price: *sqrt_price_x96,
        tick: *tick,
        liquidity: *liquidity,
        fee: pool_quote::swap_fee(*protocol_fee, *lp_fee, zero_for_one),
        ticks: e.ticks.as_ref()?,
        version: Version::V4,
    };
    let (fill, next) = swap_cl::swap_final(&now, zero_for_one, true, amount).ok()?;
    fill.complete.then_some(PoolState::Cl {
        sqrt_price_x96: next.sqrt_price,
        tick: next.tick,
        liquidity: next.liquidity,
        protocol_fee: *protocol_fee,
        lp_fee: *lp_fee,
    })
}
