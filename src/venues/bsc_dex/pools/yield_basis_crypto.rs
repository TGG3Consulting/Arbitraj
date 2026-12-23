//! Файл: venues/bsc_dex/pools/yield_basis_crypto.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — у роли cryptopool к лесенке get_dy того же блока `at` читается
//! состояние для формулы get_dy поколения v2.1.0d (math/yb_crypto.rs) одним multicall геттеров пула (то же, что читает
//! его VIEW): MATH, VIEW, precisions, balances(0/1), price_scale, A, gamma, D, future_A_gamma_time, last_timestamp,
//! packed_fee_params. Поколение — по MATH() и VIEW() пула: формула только при MATH = 0x7983…2e51 (StableswapMath v0.1.0)
//! и VIEW = 0x3504…d31f (TwocryptoView twocrypto-ng@66a3178) — их код неизменяем, сверен со сборкой (math/yb_crypto.rs).
//! Пулы v3.0.0 (POLICY YBOraclizedPolicy, другой VIEW и MATH) — без формулы (лесенка).
//! Сторона exact ⇔ формула совпала до wei со всеми точками лесенки этого чтения, годных точек ≥ 2.
//! Отказ любого нового чтения — состояние без формулы (лесенка, как раньше), не ошибка пула и не пауза.
//! Кто вызывает: pools/yield_basis_virtual.rs (attach, роль 0).
//! От чего зависит: pools/yield_basis.rs (YieldBasisMarket), pools/balancer_v1.rs (data, views), math/yb_crypto.rs,
//! math/ladder_proof.rs, quote/side_fit.rs, core/types/yield_basis_crypto.rs.
//! Настройки: dex.quoter_max_diff_pct (порог годной точки), dex.multicall3 (пакет).

use alloy_primitives::{Address, U256, address};
use serde_json::Value;

use crate::core::types::yield_basis::Preview;
use crate::core::types::yield_basis_crypto::CryptoFacts;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::{ladder_proof, yb_crypto};
use super::super::node::call;
use super::balancer_v1::{data, views};
use super::yield_basis::YieldBasisMarket;

/// Сборка v2.1.0d: адреса MATH и VIEW, заданные в конструкторе пула (исходник sourcify, строки 255-256).
const MATH: Address = address!("79839c2D74531A8222C0F555865aAc1834e82e51");
const VIEW: Address = address!("35048188c02cbc9239e1e5ecb3761eF9dfDcD31f");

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
    }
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
    ];
    let r = views(ctx, &calls, at).await?;
    if call::decode::<T::MATHCall>(&r[0])? != MATH || call::decode::<T::VIEWCall>(&r[1])? != VIEW {
        return Err(ctx.err(ErrorCode::NotApplicable, "YieldBasis 581: cryptopool не поколения v2.1.0d"));
    }
    Ok(CryptoFacts {
        precisions: call::decode::<T::precisionsCall>(&r[2])?,
        balances: [call::decode::<T::balancesCall>(&r[3])?, call::decode::<T::balancesCall>(&r[4])?],
        price_scale: call::decode::<T::price_scaleCall>(&r[5])?,
        a: call::decode::<T::ACall>(&r[6])?,
        gamma: call::decode::<T::gammaCall>(&r[7])?,
        d: call::decode::<T::DCall>(&r[8])?,
        ramping: call::decode::<T::future_A_gamma_timeCall>(&r[9])? > call::decode::<T::last_timestampCall>(&r[10])?,
        packed_fee: call::decode::<T::packed_fee_paramsCall>(&r[11])?,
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
