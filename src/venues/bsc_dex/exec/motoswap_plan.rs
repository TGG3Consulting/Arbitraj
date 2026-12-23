//! Выбор и проверка способа исполнения для одной зарегистрированной пары Motoswap.
//! Планировщик и симулятор сверяют выбранную цель с состоянием пула и разрешением кошелька.
#[path = "motoswap_path_wire.rs"]
mod path;
pub(in crate::venues::bsc_dex) use path::path_wire;

use super::{
    chain::Step,
    motoswap_wallet::{Terms, abi::IModule},
    plan::Plan,
};
use crate::{
    core::types::{PoolRef, PoolState},
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{
        ctx::Ctx,
        node::call::canonical,
        module_pin,
        pools::{direct_module, exact_wallet_tokens, motoswap, registry::Entry},
        quote::{v2_wallet_sim as sim, white_state},
        wallet::approve,
    },
};
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::Value;
/// Общий отказ без имени проверки (вызывающие вне файла и motoswap_path_wire.rs). Возвращает: NoRoute.
pub(crate) fn bad(ctx: &Ctx) -> crate::gateway::errors::GatewayError {
    failed(ctx, "маршрут или форма оплаты")
}
/// Отказ с именем непрошедшей проверки и, где есть, «ожидалось / получено». Принимает: окружение, текст проверки.
/// Возвращает: NoRoute «Motoswap: не подтверждено — …».
pub(crate) fn failed(
    ctx: &Ctx,
    why: impl std::fmt::Display,
) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::NoRoute,
        format!("Motoswap: не подтверждено — {why}"),
    )
}
pub(crate) fn shape(e: &Entry) -> Option<Address> {
    let PoolRef::Contract(pool) = e.pool.reference else {
        return None;
    };
    (matches!(e.pool.state, PoolState::Motoswap(_))
        && e.family.variant.motoswap()
        && !pool.is_zero()
        && !e.pool.token0.is_zero()
        && e.pool.token0 < e.pool.token1)
        .then_some(pool)
}
pub(crate) fn graph_target(ctx: &Ctx, e: &Entry) -> Option<(B256, Address)> {
    let pool = shape(e)?;
    let addr = ctx.dex_addr("dex.router", e.family.id).ok()?;
    (!addr.is_zero() && direct_module::configured(ctx, e.family.id).is_ok())
        .then_some((pool.into_word(), addr))
}
pub(crate) async fn terms(
    ctx: &Ctx,
    e: &Entry,
    input: Address,
    target: Address,
    at: Option<&Value>,
) -> GatewayResult<Terms> {
    let id = e.family.id;
    let pool = shape(e).ok_or_else(|| failed(ctx, "запись пула не Motoswap (shape)"))?;
    if ![e.pool.token0, e.pool.token1].contains(&input) {
        return Err(failed(ctx, format!("вход {input} не из токенов пула")));
    }
    if target.is_zero() {
        return Err(failed(ctx, "нулевой адрес цели"));
    }
    let (fee, core, fee_code) = motoswap::routing(ctx, id)?;
    let quoter = ctx.dex_addr("dex.quoter", id)?;
    if fee != quoter {
        return Err(failed(
            ctx,
            format!("FeeRouter: ожидалось {quoter} (dex.quoter), получено {fee}"),
        ));
    }
    let module_hash = if target == fee {
        if !exact_wallet_tokens::eligible_input(ctx, id, input) {
            return Err(failed(
                ctx,
                format!("вход {input} не допущен к точной оплате кошельком"),
            ));
        }
        if let Some(at) = at {
            tokio::try_join!(
                motoswap::frozen(ctx, fee, at),
                exact_wallet_tokens::check_input(ctx, id, input, at)
            )?;
        } else if !matches!(&e.pool.state,PoolState::Motoswap(s) if s.fee_router_frozen) {
            return Err(failed(ctx, "FeeRouter не заморожен (запись пула)"));
        }
        None
    } else {
        let module = graph_target(ctx, e).map(|(_, a)| a);
        if Some(target) != module {
            return Err(failed(
                ctx,
                format!("цель: ожидалось {module:?} (dex.router), получено {target}"),
            ));
        }
        let hash = if let Some(at) = at {
            let (hash, factory, router) = tokio::try_join!(
                direct_module::verified_hash(ctx, id, target, at),
                canonical(ctx, at, target, IModule::factoryCall {}),
                canonical(ctx, at, target, IModule::routerCall {})
            )?;
            let want = ctx.dex_addr("dex.factory", id)?;
            if factory != want {
                return Err(failed(
                    ctx,
                    format!("модуль factory(): ожидалось {want} (dex.factory), получено {factory}"),
                ));
            }
            if router != fee {
                return Err(failed(
                    ctx,
                    format!("модуль router(): ожидалось {fee} (FeeRouter), получено {router}"),
                ));
            }
            hash
        } else {
            direct_module::configured(ctx, id).map(|_| module_pin::UNVERIFIED)? // без блока — заготовка (расчёт)
        };
        Some(hash)
    };
    Ok(Terms {
        pool,
        target,
        fee,
        core,
        fee_code,
        module_hash,
    })
}
pub(super) async fn plan(
    ctx: &Ctx,
    s: &Step,
    payer: Address,
    height: u64,
    selected: Option<Address>,
) -> GatewayResult<Plan> {
    if !s.from_wallet || !s.to_wallet {
        return Err(failed(ctx, "шаг не из кошелька в кошелёк"));
    }
    let generation = ctx.settings.generation();
    let head = white_state::head(ctx, &format!("{height:#x}")).await?;
    let at = head.selector();
    let e = &s.entry;
    let target = selected.ok_or_else(|| failed(ctx, "способ исполнения не выбран"))?;
    let order = &s.order;
    let (t, _) = tokio::try_join!(
        terms(ctx, e, order.token_in, target, Some(&at)),
        motoswap::state(
            ctx,
            e.family,
            e.pool.reference.address(),
            (e.pool.token0, e.pool.token1),
            &at
        )
    )?;
    let o = sim::Order {
        payer,
        target,
        input: order.token_in,
        output: order.token_out,
        amount: order.amount_in,
        minimum: order.min_out,
        wire: sim::Wire::Motoswap(t),
    };
    super::fluid_lite_plan::finish(ctx, generation, head, o).await
}
pub(crate) fn probe(
    ctx: &Ctx,
    e: &Entry,
    o: &super::plan::Order,
    payer: Address,
    (now, pin): (u64, Option<B256>),
) -> GatewayResult<(Vec<approve::Approval>, Address, Bytes)> {
    let (fee, core, fee_code) = motoswap::routing(ctx, e.family.id)?;
    let pool = shape(e).ok_or_else(|| failed(ctx, "запись пула не Motoswap (shape)"))?;
    // Хеш модуля — проверенный по коду на блоке пробы (check/market_probe.rs); None — проба через FeeRouter.
    let (target, module_hash) = if let Some((_, target)) = graph_target(ctx, e)
        && let Some(hash) = pin
    {
        (target, Some(module_pin::signed(ctx, e.family.id, hash)?))
    } else if matches!(&e.pool.state,PoolState::Motoswap(s) if s.fee_router_frozen)
        && exact_wallet_tokens::eligible_input(ctx, e.family.id, o.token_in)
    {
        (fee, None)
    } else {
        return Err(failed(
            ctx,
            "нет ни модуля (dex.router, хеш проверен на блоке), ни замороженного FeeRouter с допущенным входом",
        ));
    };
    let t = Terms {
        pool,
        target,
        fee,
        core,
        fee_code,
        module_hash,
    };
    let proof = t.proof(
        &sim::Order {
            payer,
            target,
            input: o.token_in,
            output: o.token_out,
            amount: o.amount_in,
            minimum: o.min_out,
            wire: sim::Wire::Motoswap(t),
        },
        o.min_out,
        U256::from(
            now.checked_add(ctx.int("dex.deadline_s")?)
                .ok_or_else(|| failed(ctx, "срок: переполнение время + dex.deadline_s"))?,
        ),
    );
    Ok((
        approve::fork_exact(ctx, o.token_in, target, None, o.amount_in)?,
        target,
        proof.data(),
    ))
}
