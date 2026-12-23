//! Algebra Integral BasePluginV1. Его фабрика создаёт обычный плагин для каждой пары и хранит привязку.
//! Флаг BEFORE_SWAP вызывает обновление оракула и ставки. При активной внешней программе требуется отдельная проверка.
//! Плагин вне реестра (pluginByPool = 0) — общая форма без реестра (base_plugin_direct.rs). Возвращает комиссию и
//! проверенные флаги pluginConfig (их сверяет чтение пула, load_algebra_integral.rs canonical).
use super::{
    abi_algebra_integral::IAlgebraIntegralPool as Pool, families::Family, family_variant::Variant,
    nami_batch as batch,
};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::venues::bsc_dex::ctx::Ctx;
use alloy::sol;
use alloy_primitives::{Address, B256};
use serde_json::Value;

sol! {
    interface Binding {
        function factory() external view returns(address);
        function poolDeployer() external view returns(address);
        function token0() external view returns(address);
        function token1() external view returns(address);
        function defaultPluginFactory() external view returns(address);
        function algebraFactory() external view returns(address);
        function poolByPair(address a,address b) external view returns(address);
        function pluginByPool(address market) external view returns(address);
        function plugin() external view returns(address);
        function pool() external view returns(address);
        function getCurrentFee() external view returns(uint16);
        function rebalanceManager() external view returns(address);
        function limitOrderManager() external view returns(address);
        function getSecurityRegistry() external view returns(address);
        function getPoolStatus(address market) external view returns(uint8);
        function basePluginFactory() external view returns(address);
        function incentive() external view returns(address);
    }
}

pub(super) fn flags(variant: Variant) -> u8 {
    if variant == Variant::TrebleIntegral || variant.treble_spot() {
        0xd7
    } else {
        0xc1
    }
}

/// Отказ BasePluginV1 с названным условием (тот же код NotApplicable, что у bad в check). Ошибок нет.
fn refused(ctx: &Ctx, why: &str) -> crate::gateway::errors::GatewayError {
    ctx.err(ErrorCode::NotApplicable, format!("Algebra BasePluginV1: {why}"))
}

macro_rules! views {
    ($ctx:expr, $tag:expr; $( $var:ident: $addr:expr => $call:expr ),+) => {
        let [$($var),+] = batch::read($ctx,[$(batch::view($tag,$addr,$call)),+]).await?;
        $(let $var=batch::decode(&$var,$call)?;)+
    }
}

pub(in crate::venues::bsc_dex) async fn check(
    ctx: &Ctx,
    f: &Family,
    pool: Address,
    tag: &Value,
) -> GatewayResult<u16> {
    checked(ctx, f, pool, tag).await.map(|(fee, _)| fee)
}

/// Что делает: проверка пула и его плагина (как check), плюс флаги globalState подтверждённой формы — у Treble Spot
/// их две (0xd7 и 0xc1 / 0xc3, pools/treble_spot_legacy.rs), у остальных вариантов — flags(variant).
/// Возвращает: (комиссия, флаги). Ошибки: как check.
pub(in crate::venues::bsc_dex) async fn checked(
    ctx: &Ctx,
    f: &Family,
    pool: Address,
    tag: &Value,
) -> GatewayResult<(u16, u8)> {
    let generation = ctx.settings.generation();
    let bad = || {
        ctx.err(ErrorCode::NotApplicable,"Algebra BasePluginV1: регистрация, код фабрики плагина, флаги или источник комиссии изменились")
    };
    let factory = super::solidly_classic_factory::at(ctx, f, tag).await?;
    let registry = ctx.dex_addr("dex.plugin_factory", f.id)?;
    let hashes = ctx.dex_list("dex.plugin_runtime_hashes", f.id)?;
    let hashes = hashes
        .iter()
        .map(|h| h.parse::<B256>().map_err(|_| bad()))
        .collect::<GatewayResult<Vec<_>>>()?;
    if f.variant.treble_spot() {
        let fee = Box::pin(super::treble_spot::fee(ctx,f,pool,tag,(factory,registry),&hashes)).await?;
        return fresh(ctx, generation).map(|()| fee);
    }
    let (expected, treble) = match (f.variant, hashes.as_slice()) {
        (Variant::BasePluginV1 | Variant::BasePluginV12, [factory]) => (*factory, None),
        (Variant::TrebleIntegral, [factory, limit, security])
            if limit != security && !limit.is_zero() && !security.is_zero() =>
        {
            (*factory, Some((*limit, *security)))
        }
        _ => return Err(bad()),
    };
    super::solidly_classic_factory::plain(ctx, registry, expected, tag).await?;
    let templates = super::verify_algebra_dir::hashes_for(ctx, f.id).map_err(|_| bad())?;
    views!(ctx,tag; owner:pool=>Binding::factoryCall{}, current:factory=>Binding::defaultPluginFactoryCall{},
        back:registry=>Binding::algebraFactoryCall{}, deployer:factory=>Binding::poolDeployerCall{},
        token0:pool=>Binding::token0Call{}, token1:pool=>Binding::token1Call{},
        plugin:pool=>Binding::pluginCall{}, listed:registry=>Binding::pluginByPoolCall{market:pool},
        state:pool=>Pool::globalStateCall{});
    // Плагин, которого реестр не знает, — общая форма AlgebraBasePluginV1 без реестра (base_plugin_direct.rs).
    let direct = listed.is_zero() && !plugin.is_zero();
    // Те же условия по порядку; в отказе — какое именно не прошло (аудит fix3).
    let why = if owner != factory || back != factory || current != registry {
        Some("фабрика пула, фабрика плагина или реестр не совпадают".to_string())
    } else if plugin.is_zero() || (!direct && listed != plugin) {
        Some(format!("плагин пула {plugin:#x} не зарегистрирован фабрикой плагина"))
    } else if !direct && !state.unlocked {
        Some("пул заблокирован (globalState.unlocked = false)".to_string())
    } else if !direct && state.pluginConfig != flags(f.variant) {
        Some(format!(
            "pluginConfig пула {:#04x}, ожидается {:#04x}",
            state.pluginConfig,
            flags(f.variant)
        ))
    } else if token0.is_zero() || token0 >= token1 {
        Some("пара токенов пула не упорядочена".to_string())
    } else if !templates.iter().any(|hash| {
        super::verify_algebra_dir::pool_address(deployer, token0, token1, *hash) == pool
    }) {
        Some("адрес пула не выводится из деплоера и шаблонов dex.pool_code_hashes".to_string())
    } else {
        None
    };
    if let Some(why) = why {
        return Err(refused(ctx, &why));
    }
    if direct {
        views!(ctx,tag; paired:factory=>Binding::poolByPairCall{a:token0,b:token1});
        if paired != pool {
            return Err(bad());
        }
        let confirmed = super::base_plugin_direct::check(ctx, f.id, pool, plugin, tag).await?;
        return fresh(ctx, generation).map(|()| confirmed);
    }
    // swap — комиссия обмена: у вида 1.2 — ответ beforeSwap того же блока (решение 593), fee() — только для сверки.
    let (paired, market, incentive, projected, actual, swap) = if f.variant.swap_probe() {
        let (by_pair, owner) = (Binding::poolByPairCall{a:token0,b:token1}, Binding::poolCall{});
        let ([a, b, c], fees) = super::plugin_swap_fee::read(ctx, tag, [batch::view(tag,factory,by_pair.clone()),
            batch::view(tag,plugin,owner.clone()), batch::view(tag,plugin,Binding::incentiveCall{})], (pool, plugin)).await?;
        (batch::decode(&a,by_pair)?, batch::decode(&b,owner)?, batch::decode(&c,Binding::incentiveCall{})?, fees.projected, fees.view, fees.swap)
    } else {
        views!(ctx,tag; paired:factory=>Binding::poolByPairCall{a:token0,b:token1}, market:plugin=>Binding::poolCall{},
            incentive:plugin=>Binding::incentiveCall{}, projected:plugin=>Binding::getCurrentFeeCall{}, actual:pool=>Pool::feeCall{});
        (paired, market, incentive, projected, actual, actual)
    };
    let why = if paired != pool || market != pool {
        Some("poolByPair фабрики или pool() плагина указывают на другой пул".to_string())
    } else if !incentive.is_zero() {
        Some(format!("у плагина задан incentive {incentive:#x}"))
    } else if projected != actual {
        Some(format!("fee: getCurrentFee() плагина {projected} ≠ fee() пула {actual}"))
    } else {
        None
    };
    if let Some(why) = why {
        return Err(refused(ctx, &why));
    }
    if let Some((limit_hash, security_hash)) = treble {
        views!(ctx,tag; rebalance:plugin=>Binding::rebalanceManagerCall{}, limit:plugin=>Binding::limitOrderManagerCall{},
            security:plugin=>Binding::getSecurityRegistryCall{});
        if !rebalance.is_zero() {
            return Err(bad());
        }
        if !limit.is_zero() {
            super::solidly_classic_factory::plain(ctx, limit, limit_hash, tag).await?;
            views!(ctx,tag; origin:limit=>Binding::factoryCall{}, creator:limit=>Binding::poolDeployerCall{},
                base:limit=>Binding::basePluginFactoryCall{});
            if origin != factory || creator != deployer || base != registry {
                return Err(bad());
            }
        }
        if !security.is_zero() {
            super::solidly_classic_factory::plain(ctx, security, security_hash, tag).await?;
            views!(ctx,tag; origin:security=>Binding::algebraFactoryCall{}, status:security=>Binding::getPoolStatusCall{market:pool});
            if origin != factory || status != 0 {
                return Err(bad());
            }
        }
    }
    fresh(ctx, generation)?;
    Ok((swap, state.pluginConfig))
}

/// Что делает: настройки не сменились за время сверки. Принимает: окружение, поколение на старте. Возвращает: Ok.
/// Ошибки: StaleData — поколение сменилось (раньше у Treble Spot эта ветка звучала как «регистрация … изменились»).
fn fresh(ctx: &Ctx, generation: u64) -> GatewayResult<()> {
    if generation != ctx.settings.generation() {
        return Err(ctx.err(
            ErrorCode::StaleData,
            "Настройки Algebra изменились во время чтения",
        ));
    }
    Ok(())
}
