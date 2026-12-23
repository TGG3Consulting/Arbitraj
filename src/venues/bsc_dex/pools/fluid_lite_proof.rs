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
//! Решение 581 (Б1): перед сделкой те же чтения едут попутчиком лесенки (ask, ordered; pools/order_read.rs) — код ядра
//! и адрес контракта цены из фона, nonce сверяется в той же пачке.
//! Кто вызывает: pools/fluid_lite_levels.rs (load).
//! От чего зависит: pools/fluid_dex_lite.rs (IFluidLite), pools/balancer_v1.rs (data, views), math/fluid_lite_swap.rs,
//! pools/fluid_lite_center.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/fluid_dex_lite.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет).

use alloy::sol_types::SolValue;
use alloy_primitives::{Address, B256, U256, keccak256};
use serde_json::Value;

use crate::core::types::PoolState;
use crate::core::types::fluid_dex_lite::{Market, Slots, State};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::math::{fluid_lite_swap, ladder_proof};
use super::super::node::call;
use super::balancer_v1::{data, views};
use super::fluid_dex_lite::IFluidLite;
use super::fluid_lite_center as center;
use super::order_read::{Ask, Rider};
use super::registry::Entry;

/// Слоты отображений пары: _dexVariables, _centerPriceShift, _rangeShift (libraries/dexLiteSlotsLink.sol:11-15).
const MAPS: [u8; 3] = [2, 3, 4];

/// Адрес слота отображения: keccak(abi.encode(bytes8 dexId, слот)) — bytes8 выровнен влево. Ошибок нет.
pub fn mapping_slot(dex_id: [u8; 8], slot: u8) -> B256 {
    let mut key = [0u8; 32];
    key[..8].copy_from_slice(&dex_id);
    keccak256((B256::from(key), U256::from(slot)).abi_encode())
}

/// Чтения трёх слотов пары.
fn calls(dex: Address, m: Market) -> [Ask; 3] {
    let id = keccak256((m.token0, m.token1, m.salt).abi_encode());
    let dex_id: [u8; 8] = id[..8].try_into().unwrap_or_default();
    MAPS.map(|m| data(dex, IFluidLite::readFromStorageCall { slot: mapping_slot(dex_id, m) }))
}

/// Слоты пары на `at`. Ошибки: узел, ABI.
async fn slots(c: &Ctx, s: &State, at: &Value, timestamp: u64) -> GatewayResult<Slots> {
    let r = views(c, &calls(s.dex, s.market), at).await?;
    let v = |i: usize| call::decode::<IFluidLite::readFromStorageCall>(&r[i]);
    let dex_variables = v(0)?;
    let (center, external_center) = center::external(c, s, dex_variables, at).await.unzip();
    Ok(Slots { dex_variables, center_shift: v(1)?, range_shift: v(2)?, external_center, center, timestamp })
}

/// Формула из состояния записи. Ошибок нет.
fn formula(bg: &PoolState) -> Option<(&State, &Slots)> {
    match bg {
        PoolState::FluidDexLite(s) => Some((s, s.formula.as_ref()?)),
        _ => None,
    }
}

/// Решение 581 (Б1): попутные вызовы перед сделкой — три слота и цена центра у контракта, известного фону; пусто —
/// формулы в фоне нет. Ошибок нет.
pub(super) fn ask(dex: Address, m: Market, bg: Option<&PoolState>) -> Rider {
    let mut r = Rider::default();
    if let Some((_, f)) = bg.and_then(formula) {
        r.push(calls(dex, m));
        r.push(f.center.map(|a| center::price_call(a, m)));
    }
    r
}

const CUT: &str = "слоты пары не влезли в пачку лесенки (dex.load_batch) или откатились";

/// Слоты из ответов попутчика; nonce контракта цены сменился с фона — причина отказа.
fn filled(was: &Slots, r: &Rider, timestamp: u64) -> Result<Slots, &'static str> {
    let v = |i: usize| -> Option<U256> {
        call::decode::<IFluidLite::readFromStorageCall>(r.rows().get(i)?.as_ref().ok()?).ok()
    };
    let dex_variables = v(0).ok_or(CUT)?;
    if center::nonce(dex_variables) != center::nonce(was.dex_variables) {
        return Err("сменился контракт внешней цены центра (nonce) — его адрес фон ещё не прочитал");
    }
    let external_center = was.center.and_then(|_| center::price(r.rows().get(3)?.as_ref().ok()?));
    if was.center.is_some() && external_center.is_none() {
        return Err(CUT);
    }
    let (center_shift, range_shift) = (v(1).ok_or(CUT)?, v(2).ok_or(CUT)?);
    Ok(Slots { dex_variables, center_shift, range_shift, external_center, center: was.center, timestamp })
}

/// Состояние перед сделкой: с формулой, если она собралась; потеря — в журнал (order_read::lost). Ошибок нет.
pub(super) fn ordered(c: &Ctx, bg: Option<&Entry>, r: &Rider, timestamp: u64, s: State) -> State {
    let Some((e, (was, f))) = bg.and_then(|e| Some((e, formula(&e.pool.state)?))) else {
        return s;
    };
    let (out, why) = match filled(f, r, timestamp) {
        Ok(f) => (with(c, s, f), "формула не совпала с точками лесенки"),
        Err(why) => (s, why),
    };
    let full = |s: &State| s.exact.map(|x| x.then_some(0));
    super::order_read::lost(c, e, (full(was), full(&out)), why, r.cut() && why == CUT);
    out
}

/// Доказанность сторон (чистая): сторона 0 — вход token0. Ошибок нет.
pub fn exact(s: &State, f: &Slots, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| ladder_proof::proven(&s.levels[side], min_out, |x| fluid_lite_swap::swap_in(f, side == 0, x)))
}

/// Состояние со слотами и доказательством; отказ чтения — как есть. Ошибок нет.
pub(super) async fn proved(c: &Ctx, at: &Value, timestamp: u64, s: State) -> State {
    match slots(c, &s, at, timestamp).await {
        Ok(f) => with(c, s, f),
        Err(_) => s,
    }
}

/// Состояние со слотами и доказательством. Ошибок нет.
fn with(c: &Ctx, mut s: State, f: Slots) -> State {
    if let Ok(min_out) = super::super::quote::side_fit::min_units(c) {
        s.exact = exact(&s, &f, min_out);
    }
    s.formula = Some(f);
    s
}
