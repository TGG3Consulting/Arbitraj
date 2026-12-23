//! Файл: venues/bsc_dex/pools/yield_basis_crypto.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — у роли cryptopool к лесенке get_dy того же блока `at` читается
//! состояние для формулы get_dy (math/yb_crypto.rs) одним multicall геттеров пула (то же, что читает его VIEW): MATH, VIEW,
//! precisions, balances(0/1), price_scale, A, gamma, D, future_A_gamma_time, last_timestamp, packed_fee_params, POLICY.
//! Поколение — по MATH() и VIEW() пула на каждом чтении (администратор пула их меняет — тогда лесенка): v2.1.0d —
//! 0x7983…2e51 и 0x3504…d31f, v3.0.0 — 0xbfdd…ea13 и 0x1d78…c867; код этих контрактов неизменяем и сверен
//! (math/yb_crypto.rs); иные — формулы нет.
//! v3.0.0 с заданной POLICY — ещё политика комиссии (pools/yield_basis_policy.rs); иной её код — лесенка.
//! Сторона exact ⇔ формула совпала до wei со всеми точками лесенки этого чтения, годных точек ≥ 2.
//! Отказ любого нового чтения — состояние без формулы (лесенка, как раньше), не ошибка пула и не пауза.
//! Перед сделкой те же вызовы едут попутчиком лесенки, код политики — из фона (pools/yield_basis_order.rs).
//! Кто вызывает: pools/yield_basis_virtual.rs (attach, роль 0), pools/yield_basis_order.rs.
//! От чего зависит: pools/yield_basis.rs (YieldBasisMarket), pools/balancer_v1.rs (data, individual),
//! pools/yield_basis_policy.rs,
//! math/yb_crypto.rs, math/ladder_proof.rs, quote/side_fit.rs, core/types/yield_basis_crypto.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет).

use alloy_primitives::{Address, Bytes, U256, address};
use serde_json::Value;

use crate::core::types::yield_basis::Preview;
use crate::core::types::yield_basis_crypto::{CryptoFacts, Fee};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::{ladder_proof, yb_crypto};
use super::super::node::call;
use super::balancer_v1::{data, individual};
use super::order_read::Ask;
use super::yield_basis::YieldBasisMarket;
use super::yield_basis_policy::read;

/// Сборка v2.1.0d: адреса MATH и VIEW, заданные в конструкторе пула (исходник sourcify, строки 255-256).
const MATH: Address = address!("79839c2D74531A8222C0F555865aAc1834e82e51");
const VIEW: Address = address!("35048188c02cbc9239e1e5ecb3761eF9dfDcD31f");
/// Сборка v3.0.0: MATH и VIEW — неизменяемые конструктора (исходник sourcify, строки 299-300).
const MATH_V3: Address = address!("BfDdF58Cb6ef84e115fF47c10e49A80B2653EA13");
const VIEW_V3: Address = address!("1D788b7AB488bAF5E6c3609cF7f9C9b940C4C867");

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
}

/// Геттеры cryptopool.
pub(super) fn calls(pool: Address) -> [Ask; 13] {
    use ITwocrypto as T;
    [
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
    ]
}

/// Состояние cryptopool из ответов calls: факты (V3 — ещё без политики) и адрес политики, которую надо прочитать.
/// Ошибки: ABI, иное поколение.
pub(super) fn parse(ctx: &Ctx, rows: &[Result<Bytes, String>]) -> GatewayResult<(CryptoFacts, Option<Address>)> {
    use ITwocrypto as T;
    // У v2.1.0d нет POLICY() — её откат не ошибка чтения; остальные ответы обязательны.
    let (last, r) = rows.split_last().ok_or_else(|| ctx.err(ErrorCode::BadResponse, "YieldBasis 581: нет ответов"))?;
    let r = r.iter().cloned().collect::<Result<Vec<_>, _>>().map_err(|e| ctx.err(ErrorCode::BadResponse, e))?;
    let mut target = None;
    let build = (call::decode::<T::MATHCall>(&r[0])?, call::decode::<T::VIEWCall>(&r[1])?);
    let fee = if build == (MATH, VIEW) {
        Fee::V2
    } else if let Some(p) = last.as_ref().ok().filter(|_| build == (MATH_V3, VIEW_V3)) {
        target = Some(call::decode::<T::POLICYCall>(p)?).filter(|p| !p.is_zero());
        Fee::V3(None)
    } else {
        return Err(ctx.err(ErrorCode::NotApplicable, "YieldBasis 581: поколение cryptopool без формулы"));
    };
    let c = CryptoFacts {
        precisions: call::decode::<T::precisionsCall>(&r[2])?,
        balances: [call::decode::<T::balancesCall>(&r[3])?, call::decode::<T::balancesCall>(&r[4])?],
        price_scale: call::decode::<T::price_scaleCall>(&r[5])?,
        a: call::decode::<T::ACall>(&r[6])?,
        gamma: call::decode::<T::gammaCall>(&r[7])?,
        d: call::decode::<T::DCall>(&r[8])?,
        ramping: call::decode::<T::future_A_gamma_timeCall>(&r[9])? > call::decode::<T::last_timestampCall>(&r[10])?,
        packed_fee: call::decode::<T::packed_fee_paramsCall>(&r[11])?,
        fee,
    };
    Ok((c, target))
}

/// Состояние cryptopool на `at`. Ошибки: узел, ABI, иное поколение.
async fn facts(ctx: &Ctx, pool: Address, at: &Value) -> GatewayResult<CryptoFacts> {
    let (mut c, target) = parse(ctx, &individual(ctx, &calls(pool), at).await?)?;
    if let Some(p) = target {
        c.fee = Fee::V3(Some(Box::new(read(ctx, p, at).await?)));
    }
    Ok(c)
}

/// Доказанность сторон (чистая): сторона i — вход coins(i) пула. Ошибок нет.
pub fn exact(p: &Preview, c: &CryptoFacts, min_out: U256) -> [bool; 2] {
    [0, 1].map(|side| ladder_proof::proven(&p.levels[side], min_out, |x| yb_crypto::get_dy(c, side, x)))
}

/// Превью роли cryptopool — с состоянием и доказательством; иное поколение и отказ чтения — как есть. Ошибок нет.
pub(super) async fn attach(ctx: &Ctx, m: YieldBasisMarket, at: &Value, p: Preview) -> Preview {
    match facts(ctx, m.cryptopool, at).await {
        Ok(c) => with(ctx, p, c),
        Err(_) => p,
    }
}

/// Превью с состоянием и доказательством cryptopool. Ошибок нет.
pub(super) fn with(ctx: &Ctx, mut p: Preview, c: CryptoFacts) -> Preview {
    if let Ok(min_out) = super::super::quote::side_fit::min_units(ctx) {
        p.exact = exact(&p, &c, min_out);
    }
    p.crypto = Some(Box::new(c));
    p
}
