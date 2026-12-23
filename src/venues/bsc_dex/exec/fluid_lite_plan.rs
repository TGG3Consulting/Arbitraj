//! Устанавливает условия выбранного рынка и проверяет привязку модуля для проб, графа и отправки.
use super::fluid_lite_wallet::{Terms, abi::IWallet};
pub(super) use super::fluid_plan_build::{finish, hop_plan, plan};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{
        ctx::Ctx,
        module_pin, node::call::canonical,
        pools::{direct_module, fluid_dex_lite as lite, registry::Entry},
        quote::v2_wallet_sim as sim,
        wallet::approve,
    },
};
use alloy_primitives::{Address, B256, U256};
use serde_json::Value;
/// Общий отказ без имени проверки (fluid_plan_build.rs). Возвращает: NoRoute.
pub(super) fn bad(ctx: &Ctx) -> crate::gateway::errors::GatewayError {
    failed(ctx, "модуль, предел суммы или регистрация рынка")
}
/// Отказ с именем непрошедшей проверки и, где есть, «ожидалось / получено». Принимает: окружение, текст проверки.
/// Возвращает: NoRoute «Fluid DEX Lite: не подтверждено — …».
pub(super) fn failed(
    ctx: &Ctx,
    why: impl std::fmt::Display,
) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::NoRoute,
        format!("Fluid DEX Lite: не подтверждено — {why}"),
    )
}
pub(crate) fn terms(
    ctx: &Ctx,
    e: &Entry,
    target: Address,
    desired: Option<U256>,
) -> GatewayResult<Terms> {
    let s = lite::shape(e).ok_or_else(|| failed(ctx, "запись пула не Fluid DEX Lite (shape)"))?;
    // Список сборок задан; хеш — заготовка (module_pin): в поручение — только из check_module (по коду на блоке).
    let module_hash = direct_module::configured(ctx, e.family.id).map(|_| module_pin::UNVERIFIED)?;
    if target.is_zero() {
        return Err(failed(ctx, "нулевой адрес модуля"));
    }
    let router = ctx.dex_addr("dex.router", e.family.id)?;
    if target != router {
        return Err(failed(
            ctx,
            format!("модуль: ожидалось {router} (dex.router), получено {target}"),
        ));
    }
    if desired == Some(U256::ZERO) {
        return Err(failed(ctx, "желаемый выход 0"));
    }
    Ok(Terms {
        market: s.market,
        dex: s.dex,
        wrapped: s.wrapped,
        target,
        module_hash,
        desired,
    })
}
pub(crate) async fn check_module(
    ctx: &Ctx,
    e: &Entry,
    t: Terms,
    at: &Value,
) -> GatewayResult<Terms> {
    let r = lite::check(ctx, e, at).await?;
    let target = t.target;
    let (module_hash, dex, wrapped, hash, market) = tokio::try_join!(
        direct_module::verified_hash(ctx, e.family.id, target, at),
        canonical(ctx, at, target, IWallet::dexCall {}),
        canonical(ctx, at, target, IWallet::wrappedCall {}),
        canonical(ctx, at, target, IWallet::venueHashCall {}),
        canonical(
            ctx,
            at,
            target,
            IWallet::resolveCall {
                id: t
                    .market
                    .id()
                    .ok_or_else(|| failed(ctx, "id рынка не считается"))?
            }
        )
    )?;
    if dex != r.core {
        return Err(failed(
            ctx,
            format!("модуль dex(): ожидалось {}, получено {dex}", r.core),
        ));
    }
    if wrapped != t.wrapped {
        return Err(failed(
            ctx,
            format!(
                "модуль wrapped(): ожидалось {}, получено {wrapped}",
                t.wrapped
            ),
        ));
    }
    if hash != r.hash {
        return Err(failed(
            ctx,
            format!("модуль venueHash(): ожидалось {}, получено {hash}", r.hash),
        ));
    }
    if (market.token0, market.token1, market.salt)
        != (t.market.token0, t.market.token1, t.market.salt)
    {
        return Err(failed(
            ctx,
            format!(
                "модуль resolve(): ожидалось {}/{} соль {}, получено {}/{} соль {}",
                t.market.token0,
                t.market.token1,
                t.market.salt,
                market.token0,
                market.token1,
                market.salt
            ),
        ));
    }
    Ok(Terms { module_hash, ..t })
}
pub(crate) async fn graph(ctx: &Ctx, e: &Entry, input: Address, at: &Value) -> GatewayResult<()> {
    let target = ctx.dex_addr("dex.router", e.family.id)?;
    let t = terms(ctx, e, target, None)?;
    if !t
        .market
        .tokens(t.wrapped)
        .is_some_and(|v| v.contains(&input))
    {
        return Err(failed(ctx, format!("вход {input} не из токенов рынка")));
    }
    check_module(ctx, e, t, at).await?;
    Ok(())
}
pub(in crate::venues::bsc_dex) fn probe(
    ctx: &Ctx,
    e: &Entry,
    order: &super::plan::Order,
    payer: Address,
    now: u64,
    module_hash: B256,
) -> GatewayResult<(Vec<approve::Approval>, Address, alloy_primitives::Bytes)> {
    let target = ctx.dex_addr("dex.router", e.family.id)?;
    let terms = Terms { module_hash: module_pin::signed(ctx, e.family.id, module_hash)?, ..terms(ctx, e, target, None)? };
    let end = U256::from(
        now.checked_add(ctx.int("dex.deadline_s")?)
            .ok_or_else(|| failed(ctx, "срок: переполнение время + dex.deadline_s"))?,
    );
    let wire = sim::Order {
        payer,
        target,
        input: order.token_in,
        output: order.token_out,
        amount: order.amount_in,
        minimum: order.min_out,
        wire: sim::Wire::FluidDexLite(terms),
    };
    Ok((
        approve::fork_exact(ctx, order.token_in, target, None, order.amount_in)?,
        target,
        terms.proof(&wire, order.min_out, end).data(),
    ))
}

pub(crate) async fn hop_terms(
    ctx: &Ctx,
    entries: &[&Entry],
    target: Address,
    path: Vec<Address>,
    at: &Value,
) -> GatewayResult<(Terms, super::fluid_lite_hop::Route)> {
    let first = *entries
        .first()
        .ok_or_else(|| failed(ctx, "маршрут без пулов"))?;
    let seed = terms(ctx, first, target, None)?;
    let (base, version) = tokio::try_join!(
        check_module(ctx, first, seed, at),
        canonical(ctx, at, target, IWallet::hopVersionCall {})
    )?;
    if version != U256::ONE {
        return Err(failed(
            ctx,
            format!("модуль hopVersion(): ожидалось 1, получено {version}"),
        ));
    }
    let mut markets = vec![base.market];
    for &e in &entries[1..] {
        let state = lite::shape(e)
            .filter(|s| {
                e.family.id == first.family.id && s.dex == base.dex && s.wrapped == base.wrapped
            })
            .ok_or_else(|| {
                failed(
                    ctx,
                    "пул маршрута — другая DEX, другой Fluid DEX или другая обёртка",
                )
            })?;
        if !markets.contains(&state.market) {
            lite::check(ctx, e, at).await?;
        }
        markets.push(state.market);
    }
    let route = super::fluid_lite_hop::Route { markets, path };
    route
        .physical(base.wrapped)
        .ok_or_else(|| failed(ctx, "путь маршрута не сходится с рынками"))?;
    Ok((base, route))
}
