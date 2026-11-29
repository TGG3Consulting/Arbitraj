//! Файл: venues/bsc_dex/pools/nami_forms.rs
//! Что делает: принятые формы плагина Nami — основная (dex.plugin_factory, dex.plugin_beacon,
//! dex.plugin_implementation, dex.plugin_extension и хеши 2–3 из dex.plugin_runtime_hashes) и дополнительные
//! (dex.nami_plugin_forms: свой реестр плагинов, свой beacon, своя реализация и extension). Форма выбирается по
//! pluginFactory() плагина пула. Вид `anti_sniper` — реализация NamiPluginV1WithAntiSniperDiamond: beforeSwap до
//! комиссии вызывает _antiSniperBeforeSwap, который при активном сборе списывает отдельным transferFrom у
//! отправителя; пул такой формы принимается только при выключенном сборе (`anti_sniper_off`).
//! Исходник: Sourcify NamiPluginV1WithAntiSniperDiamond 0x5438f824dafcd2436020c880a9e0222617e29f80 и
//! NamiPluginV1WithAntiSniperExtension 0x3a4ed61b122ee7a33bb754fa71095ad92a857f71 (Base) —
//! contracts/plugins/modules/AntiSniperModuleUpgradeable.sol (_antiSniperBeforeSwap, _calculateCurrentFee,
//! _curveWeight), contracts/plugins/modules/extensions/AntiSniperExtensionModule.sol (antiSniperConfig,
//! startTimestamp; после старта конфигурация, кроме получателя, и время старта не меняются).
//! Кто вызывает: pools/nami.rs (check).
//! От чего зависит: ctx.rs, settings (Scope).
//! Настройки: dex.plugin_factory, dex.plugin_beacon, dex.plugin_implementation, dex.plugin_extension,
//! dex.plugin_runtime_hashes, dex.nami_plugin_forms [DEX].

use super::super::ctx::Ctx;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::scope::Scope;
use alloy::sol;
use alloy_primitives::{Address, B256};

sol! {
    interface INamiAntiSniper {
        function antiSniperConfig() external view returns(address feeReceiver,uint32 period,uint24 startingFee,bool disabledPriorStart,uint16 easeIn,uint16 easeOut);
        function startTimestamp() external view returns(uint64);
        function algebraFactory() external view returns(address);
    }
}

/// Одна принятая форма плагина.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    pub registry: Address,
    pub beacon: Address,
    pub implementation: Address,
    pub implementation_hash: B256,
    pub extension: Address,
    pub extension_hash: B256,
    /// Основная форма: реестр — defaultPluginFactory() фабрики.
    pub main: bool,
    /// Реализация с модулем AntiSniper.
    pub anti_sniper: bool,
}

/// Что делает: разбирает строку dex.nami_plugin_forms «реестр beacon реализация хеш_реализации extension
/// хеш_extension вид» (вид — plain или anti_sniper). Принимает: строку. Возвращает: форму; None — строка не по формату.
/// Ошибок нет.
pub fn parse(row: &str) -> Option<Form> {
    let p: Vec<&str> = row.split_whitespace().collect();
    let [registry, beacon, implementation, ih, extension, eh, kind] = p.as_slice() else {
        return None;
    };
    let anti_sniper = match *kind {
        "plain" => false,
        "anti_sniper" => true,
        _ => return None,
    };
    Some(Form {
        registry: registry.parse().ok()?,
        beacon: beacon.parse().ok()?,
        implementation: implementation.parse().ok()?,
        implementation_hash: ih.parse().ok()?,
        extension: extension.parse().ok()?,
        extension_hash: eh.parse().ok()?,
        main: false,
        anti_sniper,
    })
}

/// Что делает: форма для реестра плагина пула. Принимает: окружение, id DEX, хеши реализации и extension основной
/// формы, pluginFactory() плагина. Возвращает: форму. Ошибки: NotConfigured (основные адреса), NotApplicable (строка
/// dex.nami_plugin_forms не по формату или реестр не принят ни одной формой).
pub(super) fn select(
    ctx: &Ctx,
    id: &str,
    main: (B256, B256),
    registry: Address,
) -> GatewayResult<Form> {
    let addr = |key| ctx.dex_addr(key, id);
    let primary = Form {
        registry: addr("dex.plugin_factory")?,
        beacon: addr("dex.plugin_beacon")?,
        implementation: addr("dex.plugin_implementation")?,
        implementation_hash: main.0,
        extension: addr("dex.plugin_extension")?,
        extension_hash: main.1,
        main: true,
        anti_sniper: false,
    };
    if registry == primary.registry {
        return Ok(primary);
    }
    let rows = ctx
        .settings
        .get_exact("dex.nami_plugin_forms", &Scope::Dex(id.to_string()))
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    for row in rows {
        let form = row.as_str().and_then(parse).ok_or_else(|| {
            ctx.err(ErrorCode::NotApplicable, "dex.nami_plugin_forms: строка не по формату «реестр beacon реализация хеш extension хеш plain|anti_sniper»")
        })?;
        if form.registry == registry {
            return Ok(form);
        }
    }
    Err(ctx.err(
        ErrorCode::NotApplicable,
        format!("Nami: реестр плагина {registry} не принят ни одной формой (dex.plugin_factory, dex.nami_plugin_forms)"),
    ))
}

/// Что делает: выключен ли сбор AntiSniper на блоке и навсегда для этого пула. Порт условий _antiSniperBeforeSwap:
/// startingFee = 0 — модуль выключен; иначе после старта (start > 0) и по истечении period сбор нулевой, а
/// конфигурация и старт после начала торговли не меняются. Принимает: startingFee, period, startTimestamp, время блока.
/// Возвращает: true — отдельного списания у отправителя нет. Ошибок нет.
pub fn anti_sniper_off(starting_fee: u32, period: u32, start: u64, now: u64) -> bool {
    starting_fee == 0 || (start > 0 && now >= start.saturating_add(u64::from(period)))
}
