//! Файл: venues/bsc_dex/pools/fluid_lite_proof.rs
//! Что делает: решение 581 (этап 2, Fluid DEX Lite) — к лесенке пары на блоке `at` читаются в одном пакете
//! readFromStorage ядра (как чтение каталога, pools/fluid_dex_lite.rs) три слота пары: _dexVariables (2),
//! _centerPriceShift (3), _rangeShift (4) по адресу keccak(abi.encode(dexId, слот)) (libraries/dexLiteSlotsLink.sol:69-71;
//! dexId — первые 8 байт keccak(abi.encode(dexKey)), core/coreInternals.sol:12), время — из заголовка того же блока.
//! Сторона exact ⇔ _swapIn (math/fluid_lite_swap.rs) совпал до wei со всеми точками этого чтения, годных точек ≥ 2
//! (math/ladder_proof.rs; порог — quote/side_fit.rs min_units, допуск не задан — доказательства нет).
//! Цена центра из внешнего контракта (nonce ≠ 0: статическая внешняя цена или активный сдвиг центра) — centerPrice
//! по адресу AddressCalcs(DEPLOYER_CONTRACT, nonce), DEPLOYER_CONTRACT — из кода ядра (pools/fluid_lite_center.rs);
//! не прочитана — формулы нет, лесенка.
//! Отказ любого нового чтения — состояние без формулы (лесенка, как раньше), не ошибка пула и не пауза.
//! Кто вызывает: pools/fluid_lite_levels.rs (load).
//! От чего зависит: pools/fluid_dex_lite.rs (IFluidLite), pools/balancer_v1.rs (data, views), math/fluid_lite_swap.rs,
//! pools/fluid_lite_center.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/fluid_dex_lite.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет).

use alloy::sol_types::SolValue;
use alloy_primitives::{B256, U256, keccak256};
use serde_json::Value;

use crate::core::types::fluid_dex_lite::{Slots, State};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::math::{fluid_lite_swap, ladder_proof};
use super::super::node::call;
use super::balancer_v1::{data, views};
use super::fluid_dex_lite::IFluidLite;

/// Слоты отображений пары: _dexVariables, _centerPriceShift, _rangeShift (libraries/dexLiteSlotsLink.sol:11-15).
const MAPS: [u8; 3] = [2, 3, 4];

/// Адрес слота отображения: keccak(abi.encode(bytes8 dexId, слот)) — bytes8 выровнен влево. Ошибок нет.
pub fn mapping_slot(dex_id: [u8; 8], slot: u8) -> B256 {
    let mut key = [0u8; 32];
    key[..8].copy_from_slice(&dex_id);
    keccak256((B256::from(key), U256::from(slot)).abi_encode())
}

/// Слоты пары на `at`. Ошибки: узел, ABI.
async fn slots(c: &Ctx, s: &State, at: &Value, timestamp: u64) -> GatewayResult<Slots> {
    let id = keccak256((s.market.token0, s.market.token1, s.market.salt).abi_encode());
    let dex_id: [u8; 8] = id[..8].try_into().unwrap_or_default();
    let calls = MAPS.map(|m| data(s.dex, IFluidLite::readFromStorageCall { slot: mapping_slot(dex_id, m) }));
    let r = views(c, &calls, at).await?;
    let v = |i: usize| call::decode::<IFluidLite::readFromStorageCall>(&r[i]);
    let dex_variables = v(0)?;
    let external_center = super::fluid_lite_center::external(c, s, dex_variables, at).await;
    Ok(Slots { dex_variables, center_shift: v(1)?, range_shift: v(2)?, external_center, timestamp })
}

/// Доказанность сторон (чистая): сторона 0 — вход token0. Ошибок нет.
pub fn exact(s: &State, f: &Slots, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| ladder_proof::proven(&s.levels[side], min_out, |x| fluid_lite_swap::swap_in(f, side == 0, x)))
}

/// Состояние со слотами и доказательством; отказ чтения — как есть. Ошибок нет.
pub(super) async fn proved(c: &Ctx, at: &Value, timestamp: u64, mut s: State) -> State {
    let Ok(f) = slots(c, &s, at, timestamp).await else {
        return s;
    };
    if let Ok(min_out) = super::super::quote::side_fit::min_units(c) {
        s.exact = exact(&s, &f, min_out);
    }
    s.formula = Some(f);
    s
}
