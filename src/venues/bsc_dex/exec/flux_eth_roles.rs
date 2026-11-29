//! Код и фактические роли публичного роутера или отдельного проверенного модуля на одном блоке.
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{
        ctx::Ctx,
        exec::flux_eth::Market,
        node::rpc,
        pools::{exact_wallet_tokens, flux_native, registry::Entry},
    },
};
use alloy_primitives::{Address, B256, Bytes, keccak256};
use serde_json::{Value, json};
alloy::sol! {interface IRouter {
    function clPoolManager() external view returns(address);
    function binPoolManager() external view returns(address);
    function vault() external view returns(address);
    function paused() external view returns(bool);
}}
/// Общий отказ без имени проверки (вызывающие вне файла). Возвращает: NoRoute.
pub(super) fn bad(ctx: &Ctx) -> crate::gateway::errors::GatewayError {
    failed(ctx, "нативное поручение, код или разрешение")
}
/// Отказ с именем непрошедшей проверки и, где есть, «ожидалось / получено». Принимает: окружение, текст проверки.
/// Возвращает: NoRoute «Omni Flux: не подтверждено — …».
pub(super) fn failed(
    ctx: &Ctx,
    why: impl std::fmt::Display,
) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::NoRoute,
        format!("Omni Flux: не подтверждено — {why}"),
    )
}
pub(super) use crate::venues::bsc_dex::node::call::canonical as view;
async fn code(ctx: &Ctx, id: &str, target: Address, key: &str, at: &Value) -> GatewayResult<()> {
    let hash: B256 = ctx
        .dex_text(key, id)?
        .parse()
        .map_err(|_| failed(ctx, format!("{key}: не хеш")))?;
    let raw: Bytes = rpc::call(ctx, "eth_getCode", json!([target, at])).await?;
    if raw.is_empty() {
        return Err(failed(ctx, format!("код {target} пуст ({key})")));
    }
    let got = keccak256(raw);
    if got != hash {
        return Err(failed(
            ctx,
            format!("код {target}: ожидалось {hash} ({key}), получено {got}"),
        ));
    }
    Ok(())
}
pub(in crate::venues::bsc_dex) async fn checked(
    ctx: &Ctx,
    e: &Entry,
    at: &Value,
    module: bool,
) -> GatewayResult<Market> {
    let generation = ctx.settings.generation();
    let m = Market::read(ctx, e, module)?;
    if module {
        tokio::try_join!(
            flux_native::module(ctx, e, at),
            code(
                ctx,
                e.family.id,
                m.router,
                "dex.infinity_native_module_hash",
                at
            )
        )?;
        if ctx.settings.generation() != generation {
            return Err(crate::venues::bsc_dex::settings_epoch::moved(ctx));
        }
        return Ok(m);
    }
    let f = e.family;
    let check_manager = async {
        if m.bin {
            view(ctx, at, m.router, IRouter::binPoolManagerCall {}).await
        } else {
            view(ctx, at, m.router, IRouter::clPoolManagerCall {}).await
        }
    };
    let (found, (), (), (), manager, vault, paused) = tokio::try_join!(
        flux_native::market(ctx, f, m.manager, m.id, (m.wrapped, m.token), at),
        exact_wallet_tokens::check_input(ctx, f.id, m.token, at),
        code(ctx, f.id, m.router, "dex.router_runtime_hash", at),
        code(ctx, f.id, m.permit, "dex.permit2_runtime_hash", at),
        check_manager,
        view(ctx, at, m.router, IRouter::vaultCall {}),
        view(ctx, at, m.router, IRouter::pausedCall {})
    )?;
    let want = ctx.dex_addr("dex.vault", f.id)?;
    // Сдвиг поколения настроек — повтор (settings_epoch.rs), проверяется после всех чтений и раньше отказов.
    crate::venues::bsc_dex::settings_epoch::check(ctx, generation)?;
    if found.key != e.key {
        return Err(failed(
            ctx,
            format!(
                "ключ рынка: ожидалось {:?} (запись), получено {:?}",
                e.key, found.key
            ),
        ));
    }
    if manager != m.manager {
        return Err(failed(
            ctx,
            format!(
                "роутер poolManager(): ожидалось {}, получено {manager}",
                m.manager
            ),
        ));
    }
    if vault != want {
        return Err(failed(
            ctx,
            format!("роутер vault(): ожидалось {want} (dex.vault), получено {vault}"),
        ));
    }
    if paused {
        return Err(failed(ctx, "роутер paused() = true"));
    }
    Ok(m)
}
