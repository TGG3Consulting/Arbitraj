//! Файл: venues/bsc_dex/pools/base_plugin_direct.rs
//! Что делает: общая проверенная форма плагина Algebra Integral AlgebraBasePluginV1 без реестра — отдельный контракт
//! на пул, который действующий реестр плагинов DEX не знает (pluginByPool = 0): QuickSwap V4 Base (прежняя фабрика
//! BasePluginV1Factory), Treble Spot (пул USDC/TIBBIR) и любой вид семьи BasePluginV1 с таким пулом. Код плагина
//! сверяется целиком: операнды PUSH32 с адресом своего пула обнуляются, keccak256 остатка должен быть в
//! dex.plugin_direct_hashes своей DEX. Остальные immutable (AlgebraFactory и фабрика плагинов) входят в хеш как есть.
//! Комиссия — fee() пула при флагах BEFORE_SWAP и DYNAMIC_FEE, она равна getCurrentFee() плагина:
//! - Integral 1.2.2 (Sourcify 0x27535ce4c080e7ee8c23dd413f5b911fc43c2848, QuickSwap): beforeSwap пишет точку оракула и
//!   возвращает overrideFee = _getCurrentFee(средняя волатильность), getCurrentFee() — то же без записи;
//! - Integral 1.2 (Sourcify 0xed1f36fad8d03caae41fe083b17b3ff1c21ca28c, Treble Spot): beforeSwap пишет точку и через
//!   _updateFee ставит пулу setFee(_getCurrentFee(…)), overrideFee = 0 — пул берёт только что записанную lastFee.
//!   Файлы исходника: contracts/AlgebraBasePluginV1.sol (beforeSwap, getCurrentFee),
//!   contracts/plugins/DynamicFeePlugin.sol (_getCurrentFee, _updateFee), contracts/plugins/VolatilityOraclePlugin.sol,
//!   contracts/plugins/FarmingProxyPlugin.sol (afterSwap — только crossTo виртуального пула, на выплату не влияет).
//!
//! Флаги — @cryptoalgebra/integral-core/contracts/libraries/Plugins.sol (BEFORE_SWAP_FLAG = 1, DYNAMIC_FEE = 1 << 7).
//! Кто вызывает: pools/quickswap_plugin.rs, pools/treble_spot.rs, pools/base_plugin_v1.rs — когда реестр не знает
//! плагин пула.
//! От чего зависит: ctx.rs, nami_batch.rs, pools/supernova.rs (template), pools/abi_algebra_integral.rs.
//! Настройки: dex.plugin_direct_hashes [DEX].

use super::super::ctx::Ctx;
use super::abi_algebra_integral::{DYNAMIC_FEE, IAlgebraIntegralPool as Pool};
use super::nami_batch as batch;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy::sol;
use alloy_primitives::{Address, B256};
use serde_json::{Value, json};

sol! {
    interface IDirectPlugin {
        function pool() external view returns(address);
        function getCurrentFee() external view returns(uint16);
    }
}

/// Plugins.sol: BEFORE_SWAP_FLAG = 1 (флаг globalState.pluginConfig, константа протокола).
const BEFORE_SWAP: u8 = 1;

/// Что делает: хеш кода плагина с обнулёнными операндами PUSH32, равными адресу пула.
/// Принимает: runtime плагина, адрес пула. Возвращает: keccak256 нормализованного кода; None — адреса пула в коде нет.
/// Ошибок нет.
pub fn template(code: &[u8], pool: Address) -> Option<B256> {
    super::supernova::template(code, pool)
}

/// Что делает: проверяет плагин без реестра на каноническом блоке `tag` и читает комиссию пула.
/// Принимает: окружение, id DEX, пул, его плагин (pool.plugin()), канонический селектор блока.
/// Возвращает: комиссию обмена — fee() пула (равна getCurrentFee() плагина) и проверенные флаги pluginConfig пула.
/// Ошибки: NotConfigured (dex.plugin_direct_hashes), BadResponse (хеш не разбирается), InvalidAddress (код, привязка
/// к пулу, флаги или комиссия расходятся с проверенной формой), узел.
pub(super) async fn check(
    ctx: &Ctx,
    id: &str,
    pool: Address,
    plugin: Address,
    tag: &Value,
) -> GatewayResult<(u16, u8)> {
    let hashes = ctx
        .dex_list("dex.plugin_direct_hashes", id)?
        .iter()
        .map(|h| h.trim().parse::<B256>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| {
            ctx.err(
                ErrorCode::BadResponse,
                "dex.plugin_direct_hashes: нужен список keccak256",
            )
        })?;
    let [code, gs, owner, fee, projected] = batch::read(
        ctx,
        [
            ("eth_getCode", json!([plugin, tag])),
            batch::view(tag, pool, Pool::globalStateCall {}),
            batch::view(tag, plugin, IDirectPlugin::poolCall {}),
            batch::view(tag, pool, Pool::feeCall {}),
            batch::view(tag, plugin, IDirectPlugin::getCurrentFeeCall {}),
        ],
    )
    .await?;
    let gs = batch::decode(&gs, Pool::globalStateCall {})?;
    let owner = batch::decode(&owner, IDirectPlugin::poolCall {})?;
    let fee = batch::decode(&fee, Pool::feeCall {})?;
    let projected = batch::decode(&projected, IDirectPlugin::getCurrentFeeCall {})?;
    let flags = BEFORE_SWAP | DYNAMIC_FEE;
    let known = template(&code, pool).is_some_and(|h| hashes.contains(&h));
    if !known
        || gs.pluginConfig & flags != flags
        || !gs.unlocked
        || owner != pool
        || fee != projected
    {
        return Err(ctx.err(
            ErrorCode::InvalidAddress,
            "AlgebraBasePluginV1 без реестра: код, привязка к пулу, флаги или комиссия расходятся с проверенной формой",
        ));
    }
    Ok((fee, gs.pluginConfig))
}
