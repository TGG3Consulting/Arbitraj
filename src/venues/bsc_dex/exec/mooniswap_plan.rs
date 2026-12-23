//! Построение прямой транзакции и шага V5 для конкретного пула и его исходной валюты.
use super::{
    chain::Step,
    mooniswap_wallet::{Proof, Terms, abi::IModule},
    plan::{DirectCall, Plan},
};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{
        ctx::Ctx,
        node::call::canonical,
        module_pin,
        pools::{dagrow, direct_module, mooniswap, registry::Entry},
        quote::{v2_wallet_sim as sim, white_state},
        wallet::approve,
    },
};
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::Value;

/// Отказ с именем непрошедшей проверки и, где есть, «ожидалось / получено». Принимает: окружение, текст проверки.
/// Возвращает: NoRoute «Mooniswap: не совпало — …».
fn bad(ctx: &Ctx, why: impl std::fmt::Display) -> crate::gateway::errors::GatewayError {
    ctx.err(ErrorCode::NoRoute, format!("Mooniswap: не совпало — {why}"))
}
pub(crate) fn key(ctx: &Ctx, e: &Entry, input: Address) -> Option<alloy_primitives::B256> {
    let wrapped = ctx.addr("dex.native_wrapped").ok()?;
    let raw = mooniswap::shape(e, wrapped)?;
    let norm = |a: Address| if a.is_zero() { wrapped } else { a };
    let idx = raw.iter().position(|a| norm(*a) == input)?;
    let crate::core::types::PoolRef::Contract(pool) = e.pool.reference else {
        return None;
    };
    let mut key = pool.into_word();
    key[11] = if raw[idx].is_zero() {
        1
    } else if raw[1 - idx].is_zero() {
        2
    } else {
        0
    };
    Some(key)
}
pub(in crate::venues::bsc_dex) fn graph_target(
    ctx: &Ctx,
    e: &Entry,
    input: Address,
) -> Option<(alloy_primitives::B256, Address)> {
    let t = terms(
        ctx,
        e,
        input,
        ctx.dex_addr("dex.router", e.family.id).ok()?,
        false,
    )
    .ok()?;
    Some((t.market, t.target))
}
pub(crate) fn terms(
    ctx: &Ctx,
    e: &Entry,
    input: Address,
    target: Address,
    native: bool,
) -> GatewayResult<Terms> {
    let market = key(ctx, e, input)
        .ok_or_else(|| bad(ctx, format!("ключ рынка: вход {input} не из токенов пула")))?;
    // Список сборок задан; хеш — заготовка (module_pin): в поручение — только из check_module (по коду на блоке).
    let module_hash = direct_module::configured(ctx, e.family.id).map(|_| module_pin::UNVERIFIED)?;
    let wrapped = ctx.addr("dex.native_wrapped")?;
    let crate::core::types::PoolState::Mooniswap(state) = &e.pool.state else {
        return Err(bad(ctx, "состояние пула не Mooniswap"));
    };
    if !e.family.variant.mooniswap() {
        return Err(bad(ctx, "вид DEX не Mooniswap"));
    }
    let router = ctx.dex_addr("dex.router", e.family.id)?;
    if target != router {
        return Err(bad(
            ctx,
            format!("модуль: ожидалось {router} (dex.router), получено {target}"),
        ));
    }
    if target.is_zero() {
        return Err(bad(ctx, "нулевой адрес модуля"));
    }
    if native && ![e.pool.token0, e.pool.token1].contains(&wrapped) {
        return Err(bad(
            ctx,
            format!("нативная оплата: обёртки {wrapped} (dex.native_wrapped) нет в паре"),
        ));
    }
    Ok(Terms {
        market,
        target,
        wrapped,
        native,
        successor: state.successor,
        module_hash,
    })
}
/// Сверка модуля на блоке. Возвращает: условия с хешем, проверенным по коду (module_pin).
pub(crate) async fn check_module(ctx: &Ctx, e: &Entry, t: Terms, at: &Value) -> GatewayResult<Terms> {
    let (module_hash, factory, wrapped, successor, raw) = tokio::try_join!(
        direct_module::verified_hash(ctx, e.family.id, t.target, at),
        canonical(ctx, at, t.target, IModule::factoryCall {}),
        canonical(ctx, at, t.target, IModule::wrappedCall {}),
        canonical(ctx, at, t.target, IModule::hasSwapForCall {}),
        mooniswap::market(ctx, e.family, e.pool.reference.address(), at)
    )?;
    let want = ctx.dex_addr("dex.factory", e.family.id)?;
    if factory != want {
        return Err(bad(
            ctx,
            format!("модуль factory(): ожидалось {want} (dex.factory), получено {factory}"),
        ));
    }
    if wrapped != t.wrapped {
        return Err(bad(
            ctx,
            format!(
                "модуль wrapped(): ожидалось {}, получено {wrapped}",
                t.wrapped
            ),
        ));
    }
    if successor != t.successor {
        return Err(bad(
            ctx,
            format!(
                "модуль hasSwapFor(): ожидалось {}, получено {successor}",
                t.successor
            ),
        ));
    }
    if Some(raw) != mooniswap::shape(e, t.wrapped) {
        return Err(bad(
            ctx,
            format!("токены рынка на блоке {raw:?} не совпали с записью"),
        ));
    }
    Ok(Terms { module_hash, ..t })
}
pub(in crate::venues::bsc_dex) async fn check_step(
    ctx: &Ctx,
    e: &Entry,
    input: Address,
    at: &Value,
) -> GatewayResult<B256> {
    let t = terms(
        ctx,
        e,
        input,
        ctx.dex_addr("dex.router", e.family.id)?,
        false,
    )?;
    check_module(ctx, e, t, at).await.map(|t| t.module_hash)
}
pub(super) async fn plan(
    ctx: &Ctx,
    s: &Step,
    payer: Address,
    height: u64,
    pick: Option<(Address, bool)>,
) -> GatewayResult<Plan> {
    let generation = ctx.settings.generation();
    if !s.from_wallet || !s.to_wallet {
        return Err(bad(ctx, "шаг не из кошелька в кошелёк"));
    }
    let (target, native) = pick.ok_or_else(|| bad(ctx, "способ исполнения не выбран"))?;
    let e = &s.entry;
    let t = terms(ctx, e, s.order.token_in, target, native)?;
    let o = &s.order;
    let h = white_state::head(ctx, &format!("{height:#x}")).await?;
    let at = h.selector();
    let t = check_module(ctx, e, t, &at).await?;
    let order = sim::Order {
        payer,
        target,
        input: o.token_in,
        output: o.token_out,
        amount: o.amount_in,
        minimum: o.min_out,
        wire: sim::Wire::Mooniswap(t),
    };
    let deadline = U256::from(
        h.timestamp
            .to::<u64>()
            .checked_add(ctx.int("dex.deadline_s")?)
            .ok_or_else(|| bad(ctx, "срок: переполнение время блока + dex.deadline_s"))?,
    );
    let proof = t.proof(&order, o.min_out, deadline);
    sim::measure(ctx, h, order, true).await?;
    let approvals = if t.value(o.token_in, o.amount_in).is_zero() {
        let current = dagrow::allowance(ctx, o.token_in, payer, target, &at).await?;
        approve::fork_exact(ctx, o.token_in, target, Some(current), o.amount_in)?
    } else {
        vec![]
    };
    if ctx.settings.generation() != generation {
        return Err(crate::venues::bsc_dex::settings_epoch::moved(ctx));
    }
    let mut plan = Plan::new(
        ctx,
        (approvals, target, payer),
        o.token_out,
        vec![],
        o.min_out,
        deadline,
    )?;
    plan.set_direct_market(DirectCall::Mooniswap(std::sync::Arc::new(proof)));
    Ok(plan)
}
pub(crate) fn probe(
    ctx: &Ctx,
    e: &Entry,
    o: &super::plan::Order,
    payer: Address,
    (now, module_hash): (u64, B256),
) -> GatewayResult<(Vec<approve::Approval>, Address, Bytes)> {
    let target = ctx.dex_addr("dex.router", e.family.id)?;
    let t = Terms { module_hash: module_pin::signed(ctx, e.family.id, module_hash)?, ..terms(ctx, e, o.token_in, target, false)? };
    let proof = Proof {
        terms: t,
        payer,
        input: o.token_in,
        output: o.token_out,
        maximum: o.amount_in,
        minimum: o.min_out,
        deadline: U256::from(
            now.checked_add(ctx.int("dex.deadline_s")?)
                .ok_or_else(|| bad(ctx, "срок: переполнение время + dex.deadline_s"))?,
        ),
    };
    Ok((
        approve::fork_exact(ctx, o.token_in, target, None, o.amount_in)?,
        target,
        proof.data(),
    ))
}
