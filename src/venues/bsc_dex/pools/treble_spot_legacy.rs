//! Файл: venues/bsc_dex/pools/treble_spot_legacy.rs
//! Что делает: вторая законная форма пула Treble Spot (29.11.2026) — плагин AlgebraBasePluginV1, созданный фабрикой
//! плагинов по умолчанию TrebleSwap (BasePluginV1Factory из официального списка контрактов Algebra Integral 1.2 для
//! TrebleSwap: https://docs.algebra.finance/algebra-integral-documentation/overview-faq/partners/integral-1.2/trebleswap),
//! а не реестром лимитных плагинов dex.plugin_factory. Запись узла Base (tests/data/base_treble_shapes_2026-11-29.json.gz,
//! блок 63 569 121): 106 из 176 пулов фабрики такие — флаги 0xc1 или 0xc3, плагин зарегистрирован в фабрике по
//! умолчанию (pluginByPool), нет limitOrderManager / getSecurityRegistry, incentive() = 0, fee() пула = getCurrentFee()
//! плагина (tests/data/base_treble_legacy_plugins_2026-11-29.json.gz, блок 63 572 999: все 106 зарегистрированы в
//! фабрике по умолчанию, код 16 990 байт). Доверие — как у основной формы: проверенный код реестра (хеш runtime) и
//! привязка pluginByPool; дополнительно у плагина должен быть код (без кода вызов крючка обмена не вернёт селектор —
//! обмен откатится) и не должно быть подключённой фермы (её проверки для этой формы не записаны — пул отклоняется).
//! Кто вызывает: pools/treble_spot.rs fee() — когда pluginByPool основного реестра не равен плагину пула.
//! От чего зависит: nami_batch (чтения одним блоком), solidly_classic_factory::plain (код реестра), ctx.rs.
//! Настройки: dex.legacy_plugin_factory [DEX] (одна строка «адрес хеш_runtime»; не задана — форма не принимается).

use super::{
    abi_algebra_integral::IAlgebraIntegralPool as Pool, nami_batch as batch,
    solidly_classic_factory::plain,
};
use crate::{
    gateway::errors::{ErrorCode, GatewayError, GatewayResult},
    venues::bsc_dex::ctx::Ctx,
};
use alloy::sol;
use alloy_primitives::{Address, B256};
use serde_json::{Value, json};

sol! {
    interface Legacy {
        function algebraFactory() external view returns(address);
        function pluginByPool(address market) external view returns(address);
        function pool() external view returns(address);
        function getCurrentFee() external view returns(uint16);
        function incentive() external view returns(address);
    }
}

/// Флаги AlgebraBasePluginV1 в globalState.pluginConfig, встреченные у пулов этой формы (Plugins.sol: BEFORE_SWAP 1,
/// AFTER_SWAP 2, AFTER_INIT 64, DYNAMIC_FEE 128): 0xc1 и 0xc3 (с AFTER_SWAP для виртуального пула фермы).
pub(super) const FLAGS: [u8; 2] = [0xc1, 0xc3];

fn bad(ctx: &Ctx, why: &str) -> GatewayError {
    ctx.err(
        ErrorCode::NotApplicable,
        format!("Treble Spot (AlgebraBasePluginV1 фабрики по умолчанию): {why}"),
    )
}

/// Что делает: читает dex.legacy_plugin_factory — адрес и хеш runtime фабрики плагинов по умолчанию.
/// Возвращает: (адрес, хеш). Ошибки: не задана — NotApplicable с подсказкой; строка не «адрес хеш» — NotApplicable.
fn configured(ctx: &Ctx, id: &str) -> GatewayResult<(Address, B256)> {
    let rows = ctx.dex_list("dex.legacy_plugin_factory", id).map_err(|_| {
        bad(
            ctx,
            "задайте dex.legacy_plugin_factory (адрес и хеш runtime фабрики плагинов по умолчанию)",
        )
    })?;
    let [row] = rows.as_slice() else {
        return Err(bad(
            ctx,
            "dex.legacy_plugin_factory — ровно одна строка «адрес хеш»",
        ));
    };
    let mut it = row.split_whitespace();
    match (it.next(), it.next(), it.next()) {
        (Some(a), Some(h), None) => match (a.parse::<Address>(), h.parse::<B256>()) {
            (Ok(a), Ok(h)) if !a.is_zero() => Ok((a, h)),
            _ => Err(bad(
                ctx,
                "dex.legacy_plugin_factory — неверный адрес или хеш",
            )),
        },
        _ => Err(bad(ctx, "dex.legacy_plugin_factory — строка «адрес хеш»")),
    }
}

/// Что делает: проверяет пул формы AlgebraBasePluginV1 на блоке `at` (общие роли пула — фабрика, токены, деплоер,
/// CREATE2 и poolByPair — уже сверены в treble_spot.rs fee()).
/// Принимает: окружение, id DEX, пул, плагин пула, фабрику пулов, флаги globalState, канонический блок.
/// Возвращает: действующую комиссию пула (fee(), миллионные). Ошибки: NotApplicable — форма не подтверждена; сбои узла.
pub(super) async fn fee(
    ctx: &Ctx,
    id: &str,
    pool: Address,
    plugin: Address,
    factory: Address,
    flags: u8,
    at: &Value,
) -> GatewayResult<u16> {
    if !FLAGS.contains(&flags) {
        return Err(bad(ctx, "флаги плагина отличаются от 0xc1 / 0xc3"));
    }
    let (registry, runtime) = configured(ctx, id)?;
    plain(ctx, registry, runtime, at).await?;
    let origin = Legacy::algebraFactoryCall {};
    let bound = Legacy::pluginByPoolCall { market: pool };
    let [o, b, code] = batch::read(
        ctx,
        [
            batch::view(at, registry, origin.clone()),
            batch::view(at, registry, bound.clone()),
            ("eth_getCode", json!([plugin, at])),
        ],
    )
    .await?;
    if batch::decode(&o, origin)? != factory || batch::decode(&b, bound)? != plugin {
        return Err(bad(
            ctx,
            "плагин не зарегистрирован в фабрике плагинов по умолчанию",
        ));
    }
    if code.is_empty() {
        return Err(bad(
            ctx,
            "по адресу плагина нет кода — обмен пула откатится",
        ));
    }
    let market = Legacy::poolCall {};
    let projected = Legacy::getCurrentFeeCall {};
    let farm = Legacy::incentiveCall {};
    let live = Pool::feeCall {};
    let [m, p, i, l] = batch::read(
        ctx,
        [
            batch::view(at, plugin, market.clone()),
            batch::view(at, plugin, projected.clone()),
            batch::view(at, plugin, farm.clone()),
            batch::view(at, pool, live.clone()),
        ],
    )
    .await?;
    let live = batch::decode(&l, live)?;
    if batch::decode(&m, market)? != pool || batch::decode(&p, projected)? != live {
        return Err(bad(
            ctx,
            "плагин привязан к другому пулу или комиссия расходится",
        ));
    }
    if !batch::decode(&i, farm)?.is_zero() {
        return Err(bad(
            ctx,
            "к плагину подключена ферма — её проверка для этой формы не записана",
        ));
    }
    Ok(live)
}
