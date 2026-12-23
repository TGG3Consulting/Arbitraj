//! Файл: venues/bsc_dex/pools/yield_basis_crypto.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — у роли cryptopool к лесенке get_dy того же блока `at` читается
//! состояние для формулы get_dy (math/yb_crypto.rs) одним multicall геттеров пула (то же, что читает его VIEW): MATH, VIEW,
//! precisions, balances(0/1), price_scale, A, gamma, D, future_A_gamma_time, last_timestamp, packed_fee_params, POLICY.
//! Поколение — по MATH() и VIEW() пула на каждом чтении (администратор пула их меняет — тогда лесенка): v2.1.0d —
//! 0x7983…2e51 и 0x3504…d31f, v3.0.0 — 0xbfdd…ea13 и 0x1d78…c867; код этих контрактов неизменяем и сверен
//! (math/yb_crypto.rs); иные — формулы нет.
//! v3.0.0 с заданной POLICY — ещё код политики (eth_getCode) и один multicall её геттеров is_killed, config, state,
//! cached_A, get_report (отчёт Pyth и курс crvUSD готовыми) и времени блока (getCurrentBlockTimestamp Multicall3).
//! Политика — только YBOraclizedPolicy.vy twocrypto-ng@201be44: исполняемая часть кода совпала по длине и keccak; иная —
//! лесенка.
//! Сторона exact ⇔ формула совпала до wei со всеми точками лесенки этого чтения, годных точек ≥ 2.
//! Отказ любого нового чтения — состояние без формулы (лесенка, как раньше), не ошибка пула и не пауза.
//! Кто вызывает: pools/yield_basis_virtual.rs (attach, роль 0).
//! От чего зависит: pools/yield_basis.rs (YieldBasisMarket), pools/balancer_v1.rs (data, individual, views), node/rpc.rs,
//! math/yb_crypto.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/yield_basis_crypto.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет, время блока).

use alloy_primitives::{Address, B256, Bytes, U256, address, b256, keccak256};
use serde_json::{Value, json};

use crate::core::types::yield_basis::Preview;
use crate::core::types::yield_basis_crypto::{CryptoFacts, Fee, Policy};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::{ladder_proof, yb_crypto};
use super::super::node::{call, rpc};
use super::balancer_v1::{data, individual, views};
use super::yield_basis::YieldBasisMarket;

/// Сборка v2.1.0d: адреса MATH и VIEW, заданные в конструкторе пула (исходник sourcify, строки 255-256).
const MATH: Address = address!("79839c2D74531A8222C0F555865aAc1834e82e51");
const VIEW: Address = address!("35048188c02cbc9239e1e5ecb3761eF9dfDcD31f");
/// Сборка v3.0.0: MATH и VIEW — неизменяемые конструктора (исходник sourcify, строки 299-300).
const MATH_V3: Address = address!("BfDdF58Cb6ef84e115fF47c10e49A80B2653EA13");
const VIEW_V3: Address = address!("1D788b7AB488bAF5E6c3609cF7f9C9b940C4C867");
/// YBOraclizedPolicy@201be44: длина и keccak исполняемой части, длина хвоста неизменяемых.
const POLICY_BODY: usize = 13291;
const POLICY_TAIL: usize = 416;
const POLICY_HASH: B256 = b256!("0edd2adcb501f1e36d254ad9d2ccb6c94f289aceaeac23ca78eef04f95317434");

alloy::sol! {
    interface ITwocrypto {
        function MATH() external view returns (address);
        function VIEW() external view returns (address);
        function precisions() external view returns (uint256[2]);
        function balances(uint256 i) external view returns (uint256);
        function price_scale() external view returns (uint256);
        function A() external view returns (uint256);
        function gamma() external view returns (uint256);
        function D() external view returns (uint256);
        function future_A_gamma_time() external view returns (uint256);
        function last_timestamp() external view returns (uint256);
        function packed_fee_params() external view returns (uint256);
        function POLICY() external view returns (address);
    }
    interface IYbPolicy {
        function is_killed() external view returns (bool);
        function config() external view returns (uint256[9]);
        function state() external view returns (uint256[8]);
        function cached_A() external view returns (uint256);
        function get_report() external view returns (uint256[3]);
    }
    interface IBlockTime {
        function getCurrentBlockTimestamp() external view returns (uint256);
    }
}

/// Политика ли это YBOraclizedPolicy@201be44 (по коду). Ошибок нет.
pub fn is_oraclized(code: &[u8]) -> bool {
    code.len() == POLICY_BODY + POLICY_TAIL && keccak256(&code[..POLICY_BODY]) == POLICY_HASH
}

/// Политика из ответов геттеров: config (base_fee, capture, fallback_fee, relax_time, …), state (last_update_ts, fast_ema,
/// slow_ema, price_scale, xp0, xp1, D, last_prices), get_report (USD, coin0, время наблюдения мкс), время блока.
pub fn policy(killed: bool, c: [U256; 9], s: [U256; 8], cached_a: U256, r: [U256; 3], now: U256) -> Policy {
    Policy {
        killed,
        base_fee: c[0],
        capture: c[1],
        fallback_fee: c[2],
        relax_time: c[3],
        price_scale: s[3],
        xp: [s[4], s[5]],
        d: s[6],
        cached_a,
        asset_price: r[0],
        coin0_price: r[1],
        age_us: now.saturating_mul(U256::from(1_000_000u32)).saturating_sub(r[2]),
    }
}

/// Чтения политики на `at`. Ошибки: узел, ABI, иной код.
async fn read_policy(ctx: &Ctx, p: Address, at: &Value) -> GatewayResult<Policy> {
    use IYbPolicy as P;
    let calls = [
        data(p, P::is_killedCall {}),
        data(p, P::configCall {}),
        data(p, P::stateCall {}),
        data(p, P::cached_ACall {}),
        data(p, P::get_reportCall {}),
        data(ctx.addr("dex.multicall3")?, IBlockTime::getCurrentBlockTimestampCall {}),
    ];
    let (code, r): (Bytes, _) =
        tokio::try_join!(rpc::call(ctx, "eth_getCode", json!([p, at])), views(ctx, &calls, at))?;
    if !is_oraclized(&code) {
        return Err(ctx.err(ErrorCode::NotApplicable, "YieldBasis 581: политика комиссии cryptopool не перенесена"));
    }
    Ok(policy(
        call::decode::<P::is_killedCall>(&r[0])?,
        call::decode::<P::configCall>(&r[1])?,
        call::decode::<P::stateCall>(&r[2])?,
        call::decode::<P::cached_ACall>(&r[3])?,
        call::decode::<P::get_reportCall>(&r[4])?,
        call::decode::<IBlockTime::getCurrentBlockTimestampCall>(&r[5])?,
    ))
}

/// Состояние cryptopool на `at`. Ошибки: узел, ABI, иное поколение.
async fn facts(ctx: &Ctx, pool: Address, at: &Value) -> GatewayResult<CryptoFacts> {
    use ITwocrypto as T;
    let calls = [
        data(pool, T::MATHCall {}),
        data(pool, T::VIEWCall {}),
        data(pool, T::precisionsCall {}),
        data(pool, T::balancesCall { i: U256::ZERO }),
        data(pool, T::balancesCall { i: U256::ONE }),
        data(pool, T::price_scaleCall {}),
        data(pool, T::ACall {}),
        data(pool, T::gammaCall {}),
        data(pool, T::DCall {}),
        data(pool, T::future_A_gamma_timeCall {}),
        data(pool, T::last_timestampCall {}),
        data(pool, T::packed_fee_paramsCall {}),
        data(pool, T::POLICYCall {}),
    ];
    // У v2.1.0d нет POLICY() — её откат не ошибка чтения; остальные ответы обязательны.
    let mut r = individual(ctx, &calls, at).await?;
    let policy = r.pop().and_then(|p| p.ok());
    let r = r.into_iter().collect::<Result<Vec<_>, _>>().map_err(|e| ctx.err(ErrorCode::BadResponse, e))?;
    let build = (call::decode::<T::MATHCall>(&r[0])?, call::decode::<T::VIEWCall>(&r[1])?);
    let fee = if build == (MATH, VIEW) {
        Fee::V2
    } else if let Some(p) = policy.filter(|_| build == (MATH_V3, VIEW_V3)) {
        let p = call::decode::<T::POLICYCall>(&p)?;
        Fee::V3(if p.is_zero() { None } else { Some(Box::new(read_policy(ctx, p, at).await?)) })
    } else {
        return Err(ctx.err(ErrorCode::NotApplicable, "YieldBasis 581: поколение cryptopool без формулы"));
    };
    Ok(CryptoFacts {
        precisions: call::decode::<T::precisionsCall>(&r[2])?,
        balances: [call::decode::<T::balancesCall>(&r[3])?, call::decode::<T::balancesCall>(&r[4])?],
        price_scale: call::decode::<T::price_scaleCall>(&r[5])?,
        a: call::decode::<T::ACall>(&r[6])?,
        gamma: call::decode::<T::gammaCall>(&r[7])?,
        d: call::decode::<T::DCall>(&r[8])?,
        ramping: call::decode::<T::future_A_gamma_timeCall>(&r[9])? > call::decode::<T::last_timestampCall>(&r[10])?,
        packed_fee: call::decode::<T::packed_fee_paramsCall>(&r[11])?,
        fee,
    })
}

/// Доказанность сторон (чистая): сторона i — вход coins(i) пула. Ошибок нет.
pub fn exact(p: &Preview, c: &CryptoFacts, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| ladder_proof::proven(&p.levels[side], min_out, |x| yb_crypto::get_dy(c, side, x)))
}

/// Превью роли cryptopool — с состоянием и доказательством; иное поколение и отказ чтения — как есть. Ошибок нет.
pub(super) async fn attach(ctx: &Ctx, m: YieldBasisMarket, at: &Value, mut p: Preview) -> Preview {
    let Ok(c) = facts(ctx, m.cryptopool, at).await else {
        return p;
    };
    if let Ok(min_out) = super::super::quote::side_fit::min_units(ctx) {
        p.exact = exact(&p, &c, min_out);
    }
    p.crypto = Some(Box::new(c));
    p
}
