//! Реестр, байткод прокси плагина и реализация Beacon QuickSwap V4 Base.
//! Плагин, которого действующий реестр не знает (pluginByPool = 0), проверяется формой без beacon — base_plugin_direct.rs.
use super::super::{
    ctx::Ctx,
    node::{call, rpc},
};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy::sol;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, b256, keccak256};
use serde_json::json;

sol! {
    interface IQuickPlugin {
        function plugin() external view returns (address);
        function defaultPluginFactory() external view returns (address);
        function pluginByPool(address pool) external view returns (address);
        function implementation() external view returns (address);
    }
}

const BEACON_SLOT: B256 = b256!("a3f0ad74e5423aebfd80d3ef4346578335a9a72aeaee59ff6cb3582b35133d50");
/// Сверяет immutable пула и хеш нормализованного байткода AlgebraPluginProxy.
pub(super) fn proxy_matches(code: &[u8], pool: Address, offset: usize, expected: B256) -> bool {
    let Some(end) = offset.checked_add(32) else {
        return false;
    };
    if code.get(offset..end) != Some(pool.into_word().as_slice()) {
        return false;
    }
    let mut normalized = code.to_vec();
    normalized[offset..end].fill(0);
    keccak256(normalized) == expected
}

async fn at<C: SolCall>(
    ctx: &Ctx,
    to: Address,
    method: C,
    tag: &serde_json::Value,
) -> GatewayResult<C::Return> {
    let input = Bytes::from(method.abi_encode());
    let out: Bytes = rpc::call(ctx, "eth_call", json!([{"to":to,"input":input},tag])).await?;
    call::decode::<C>(&out)
}

/// Что делает: проверяет плагин пула QuickSwap V4 Base на каноническом блоке тега `tag`.
/// Принимает: окружение, id DEX, пул, тег блока. Возвращает: None — прокси с beacon (комиссия — fee() пула при чтении);
/// Some((канонический селектор блока, комиссия, флаги)) — плагин без реестра, комиссия — ответ beforeSwap на этом
/// блоке (base_plugin_direct.rs). Ошибки: NotApplicable / InvalidAddress (форма), StaleData, узел.
pub async fn check(
    ctx: &Ctx,
    id: &str,
    pool: Address,
    tag: &str,
) -> GatewayResult<Option<(serde_json::Value, u16, u8)>> {
    let generation = ctx.settings.generation();
    network(ctx)?;
    let binding_error = || {
        ctx.err(
            ErrorCode::NotApplicable,
            "QuickSwap: нужны один хеш шаблона proxy и смещение immutable pool",
        )
    };
    let hashes = ctx.dex_list("dex.plugin_runtime_hashes", id)?;
    let [template] = hashes.as_slice() else {
        return Err(binding_error());
    };
    let template: B256 = template.trim().parse().map_err(|_| binding_error())?;
    let offset =
        usize::try_from(ctx.dex_int("dex.plugin_pool_offset", id)?).map_err(|_| binding_error())?;
    #[derive(serde::Deserialize)]
    struct Header {
        hash: B256,
    }
    let head: Header = rpc::call(ctx, "eth_getBlockByNumber", json!([tag, false])).await?;
    let canonical = json!({"blockHash":head.hash, "requireCanonical":true});
    let factory = ctx.dex_addr("dex.factory", id)?;
    let registry = ctx.dex_addr("dex.plugin_factory", id)?;
    let beacon = ctx.dex_addr("dex.plugin_beacon", id)?;
    let expected = ctx.dex_addr("dex.plugin_implementation", id)?;
    let selected = IQuickPlugin::pluginByPoolCall { pool };
    let (plugin, active, listed, actual) = tokio::try_join!(
        at(ctx, pool, IQuickPlugin::pluginCall {}, &canonical),
        at(
            ctx,
            factory,
            IQuickPlugin::defaultPluginFactoryCall {},
            &canonical
        ),
        at(ctx, registry, selected, &canonical),
        at(ctx, beacon, IQuickPlugin::implementationCall {}, &canonical)
    )?;
    // Плагин без beacon (AlgebraBasePluginV1 прежней фабрики): реестр его не знает — своя проверенная форма.
    if listed.is_zero() && !plugin.is_zero() {
        let (fee, flags) =
            super::base_plugin_direct::check(ctx, id, pool, plugin, &canonical).await?;
        return fresh(ctx, generation).map(|()| Some((canonical, fee, flags)));
    }
    if active != registry || plugin != listed || actual != expected {
        return Err(ctx.err(
            ErrorCode::InvalidAddress,
            "QuickSwap: изменился реестр, плагин пула или реализация beacon",
        ));
    }
    let (code, word): (Bytes, B256) = tokio::try_join!(
        rpc::call(ctx, "eth_getCode", json!([plugin, canonical])),
        rpc::call(
            ctx,
            "eth_getStorageAt",
            json!([plugin, BEACON_SLOT, canonical])
        )
    )?;
    if Address::from_word(word) != beacon || !proxy_matches(&code, pool, offset, template) {
        return Err(ctx.err(
            ErrorCode::InvalidAddress,
            "QuickSwap: прокси плагина, его immutable pool или beacon расходятся с проверенными",
        ));
    }
    fresh(ctx, generation).map(|()| None)
}

/// Что делает: сеть площадки до любых запросов к узлу — dex.evm_chain_id задана и совпадает с chainId профиля
/// площадки (settings/evm_profiles.rs configured). Принимает: окружение. Возвращает: Ok.
/// Ошибки: NotConfigured — dex.evm_chain_id не задана; NotApplicable — сеть не та (или у площадки нет профиля сети).
fn network(ctx: &Ctx) -> GatewayResult<()> {
    let Some(actual) = ctx.chain_id() else {
        return Err(ctx.not_set(
            "dex.evm_chain_id",
            "QuickSwap: не задана dex.evm_chain_id площадки — сеть плагина не проверить",
        ));
    };
    let venue = ctx.venue().0;
    let expected =
        crate::settings::evm_profiles::configured(&ctx.settings, &venue).map(|p| p.evm_chain_id);
    if expected != Some(actual) {
        return Err(ctx.err(
            ErrorCode::NotApplicable,
            format!(
                "QuickSwap: не та сеть — dex.evm_chain_id = {actual}, профиль площадки {venue}: {expected:?}"
            ),
        ));
    }
    Ok(())
}

/// Что делает: настройки не менялись за время сверки. Принимает: окружение, поколение настроек на старте.
/// Возвращает: Ok. Ошибки: StaleData — поколение сменилось.
fn fresh(ctx: &Ctx, generation: u64) -> GatewayResult<()> {
    if generation != ctx.settings.generation() {
        return Err(ctx.err(
            ErrorCode::StaleData,
            "QuickSwap: настройки изменились во время сверки",
        ));
    }
    Ok(())
}
