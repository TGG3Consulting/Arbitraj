//! Файл: venues/bsc_dex/pools/yield_basis_policy.rs
//! Что делает: решение 581 (этап 2, YieldBasis cryptopool v3.0.0) — чтение политики комиссии пула на блоке `at`: код
//! (eth_getCode) и один multicall геттеров is_killed, config, state, cached_A, get_report (отчёт Pyth и курс crvUSD
//! готовыми) и времени блока (getCurrentBlockTimestamp Multicall3).
//! Политика — только YBOraclizedPolicy.vy twocrypto-ng@201be44: исполняемая часть кода совпала по длине и keccak; иная —
//! ошибка (лесенка). Код контракта неизменяем: перед сделкой (pools/yield_basis_order.rs) он не перечитывается — сверяется
//! адрес POLICY() с прочитанным в фоне.
//! Кто вызывает: pools/yield_basis_crypto.rs (read), pools/yield_basis_order.rs (calls, parse); тесты (qpause_581_yb_v3).
//! От чего зависит: pools/balancer_v1.rs (data, views), node/rpc.rs, core/types/yield_basis_crypto.rs (Policy).
//! Настройки: dex.multicall3 (пакет, время блока).

use alloy_primitives::{Address, B256, Bytes, U256, b256, keccak256};
use serde_json::{Value, json};

use crate::core::types::yield_basis_crypto::Policy;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::{call, rpc};
use super::balancer_v1::{data, views};
use super::order_read::Ask;

/// YBOraclizedPolicy@201be44: длина и keccak исполняемой части, длина хвоста неизменяемых.
const POLICY_BODY: usize = 13291;
const POLICY_TAIL: usize = 416;
const POLICY_HASH: B256 = b256!("0edd2adcb501f1e36d254ad9d2ccb6c94f289aceaeac23ca78eef04f95317434");

alloy::sol! {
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
pub fn policy(address: Address, killed: bool, c: [U256; 9], s: [U256; 8], cached_a: U256, r: [U256; 3], now: U256) -> Policy {
    Policy {
        address,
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

/// Геттеры политики `p` и время блока.
pub(super) fn calls(ctx: &Ctx, p: Address) -> GatewayResult<[Ask; 6]> {
    use IYbPolicy as P;
    Ok([
        data(p, P::is_killedCall {}),
        data(p, P::configCall {}),
        data(p, P::stateCall {}),
        data(p, P::cached_ACall {}),
        data(p, P::get_reportCall {}),
        data(ctx.addr("dex.multicall3")?, IBlockTime::getCurrentBlockTimestampCall {}),
    ])
}

/// Политика `p` из ответов calls. Ошибки: ABI.
pub(super) fn parse(p: Address, r: &[Bytes]) -> GatewayResult<Policy> {
    use IYbPolicy as P;
    Ok(policy(
        p,
        call::decode::<P::is_killedCall>(&r[0])?,
        call::decode::<P::configCall>(&r[1])?,
        call::decode::<P::stateCall>(&r[2])?,
        call::decode::<P::cached_ACall>(&r[3])?,
        call::decode::<P::get_reportCall>(&r[4])?,
        call::decode::<IBlockTime::getCurrentBlockTimestampCall>(&r[5])?,
    ))
}

/// Чтения политики на `at`. Ошибки: узел, ABI, иной код.
pub(super) async fn read(ctx: &Ctx, p: Address, at: &Value) -> GatewayResult<Policy> {
    let asks = calls(ctx, p)?;
    let (code, r): (Bytes, _) =
        tokio::try_join!(rpc::call(ctx, "eth_getCode", json!([p, at])), views(ctx, &asks, at))?;
    if !is_oraclized(&code) {
        return Err(ctx.err(ErrorCode::NotApplicable, "YieldBasis 581: политика комиссии cryptopool не перенесена"));
    }
    parse(p, &r)
}
