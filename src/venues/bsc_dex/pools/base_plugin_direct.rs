//! Файл: venues/bsc_dex/pools/base_plugin_direct.rs
//! Что делает: общая проверенная форма плагина Algebra Integral AlgebraBasePluginV1 без реестра — отдельный контракт
//! на пул, который действующий реестр плагинов DEX не знает (pluginByPool = 0): QuickSwap V4 Base (прежняя фабрика
//! BasePluginV1Factory) и виды BasePluginV1 / Treble V4 с таким пулом. У Treble Spot такой плагин — форма фабрики
//! по умолчанию с её собственной проверкой (treble_spot_legacy.rs, dex.legacy_plugin_factory), сюда он не идёт. Код плагина
//! сверяется целиком: операнды PUSH32 с адресом своего пула обнуляются, keccak256 остатка должен быть в
//! dex.plugin_direct_hashes своей DEX. Остальные immutable (AlgebraFactory и фабрика плагинов) входят в хеш как есть.
//! Комиссия — та, что даст сам beforeSwap на блоке чтения: он вызывается через eth_call от имени пула (запись точки
//! оракула остаётся внутри eth_call). View getCurrentFee() для этого не годится: средняя волатильность без записи
//! новой точки интерполируется иначе, чем после записи (комментарий getSingleTimepoint в VolatilityOraclePlugin.sol;
//! на записи блока 63576597 у пула bAP3X/cbBTC fee() = 2029, ответ beforeSwap и квотер — 2883).
//! - Integral 1.2.2 (Sourcify 0x27535ce4c080e7ee8c23dd413f5b911fc43c2848, QuickSwap): beforeSwap пишет точку оракула и
//!   возвращает overrideFee = _getCurrentFee(средняя волатильность) — это и есть комиссия обмена;
//! - Integral 1.2 (Sourcify 0xed1f36fad8d03caae41fe083b17b3ff1c21ca28c, пример — Treble Spot): beforeSwap ставит пулу
//!   setFee(_getCurrentFee(…)) и возвращает overrideFee = 0 — новое значение eth_call не возвращает, поэтому такая
//!   форма принимается только с плоской кривой (alpha1 = alpha2 = 0): комиссия = baseFee из feeConfig().
//!   Файлы исходника: contracts/AlgebraBasePluginV1.sol (beforeSwap, getCurrentFee),
//!   contracts/plugins/DynamicFeePlugin.sol (_getCurrentFee, _updateFee), contracts/plugins/VolatilityOraclePlugin.sol,
//!   contracts/plugins/FarmingProxyPlugin.sol (afterSwap — только crossTo виртуального пула, на выплату не влияет).
//!
//! Флаги — @cryptoalgebra/integral-core/contracts/libraries/Plugins.sol (BEFORE_SWAP_FLAG = 1, DYNAMIC_FEE = 1 << 7).
//! Кто вызывает: pools/quickswap_plugin.rs, pools/base_plugin_v1.rs — когда реестр не знает плагин пула.
//! От чего зависит: ctx.rs, nami_batch.rs, pools/supernova.rs (template), pools/abi_algebra_integral.rs.
//! Настройки: dex.plugin_direct_hashes [DEX].

use super::super::ctx::Ctx;
use super::abi_algebra_integral::{DYNAMIC_FEE, IAlgebraIntegralPool as Pool};
use super::nami_batch as batch;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy::{sol, sol_types::SolCall};
use alloy_primitives::{Address, B256, Bytes};
use serde_json::{Value, json};

sol! {
    interface IDirectPlugin {
        function pool() external view returns(address);
        function feeConfig() external view returns(uint16 alpha1,uint16 alpha2,uint32 beta1,uint32 beta2,uint16 gamma1,uint16 gamma2,uint16 baseFee);
        function beforeSwap(address sender,address recipient,bool zeroToOne,int256 amount,uint160 limit,bool prepaid,bytes data) external returns(bytes4 response,uint24 overrideFee,uint24 pluginFee);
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

/// Что делает: комиссия обмена по ответу beforeSwap и feeConfig. Принимает: overrideFee и pluginFee ответа,
/// (alpha1, alpha2, baseFee). Возвращает: комиссию; None — pluginFee ≠ 0, комиссия вне uint16 или форма 1.2
/// (overrideFee = 0) с адаптивной кривой. Ошибок нет.
pub fn swap_fee(override_fee: u32, plugin_fee: u32, config: (u16, u16, u16)) -> Option<u16> {
    if plugin_fee != 0 {
        return None;
    }
    match override_fee {
        0 if config.0 | config.1 == 0 => Some(config.2),
        0 => None,
        fee => u16::try_from(fee).ok(),
    }
}

/// Что делает: проверяет плагин без реестра на каноническом блоке `tag` и читает комиссию обмена.
/// Принимает: окружение, id DEX, пул, его плагин (pool.plugin()), канонический селектор блока.
/// Возвращает: комиссию обмена (ответ beforeSwap от имени пула) и проверенные флаги pluginConfig пула.
/// Ошибки: NotConfigured (dex.plugin_direct_hashes), BadResponse (хеш не разбирается), InvalidAddress (код, привязка
/// к пулу, флаги или ответ beforeSwap расходятся с проверенной формой), узел.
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
    let probe = IDirectPlugin::beforeSwapCall {
        sender: pool,
        recipient: pool,
        zeroToOne: true,
        amount: Default::default(),
        limit: Default::default(),
        prepaid: false,
        data: Bytes::new(),
    };
    let [code, gs, owner, config, before] = batch::read(
        ctx,
        [
            ("eth_getCode", json!([plugin, tag])),
            batch::view(tag, pool, Pool::globalStateCall {}),
            batch::view(tag, plugin, IDirectPlugin::poolCall {}),
            batch::view(tag, plugin, IDirectPlugin::feeConfigCall {}),
            (
                "eth_call",
                json!([{"from":pool,"to":plugin,"data":Bytes::from(probe.abi_encode())},tag]),
            ),
        ],
    )
    .await?;
    let gs = batch::decode(&gs, Pool::globalStateCall {})?;
    let owner = batch::decode(&owner, IDirectPlugin::poolCall {})?;
    let config = batch::decode(&config, IDirectPlugin::feeConfigCall {})?;
    let before = batch::decode(&before, probe)?;
    let fee = swap_fee(
        before.overrideFee.to::<u32>(),
        before.pluginFee.to::<u32>(),
        (config.alpha1, config.alpha2, config.baseFee),
    );
    let flags = BEFORE_SWAP | DYNAMIC_FEE;
    let known = template(&code, pool).is_some_and(|h| hashes.contains(&h));
    match fee {
        Some(fee)
            if known
                && gs.pluginConfig & flags == flags
                && gs.unlocked
                && owner == pool
                && before.response.as_slice() == IDirectPlugin::beforeSwapCall::SELECTOR =>
        {
            Ok((fee, gs.pluginConfig))
        }
        _ => Err(ctx.err(
            ErrorCode::InvalidAddress,
            "AlgebraBasePluginV1 без реестра: код, привязка к пулу, флаги или ответ beforeSwap расходятся с проверенной формой",
        )),
    }
}
