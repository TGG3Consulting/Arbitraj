//! Original two-way LLAMMA quotes and presend verification for an explicitly selected wallet.
//! The signed bound always uses ERC20 balances, including WETH when present.
use super::{
    chain::Step,
    llamma_wallet::{Terms, abi::IModule},
    plan::{DirectCall, Plan},
};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{
        ctx::Ctx,
        node::call::canonical,
        module_pin,
        pools::{dagrow, direct_module, family_variant::Variant, llamma, registry::Entry},
        quote::{v2_wallet_sim as sim, white_state},
        wallet::approve,
    },
};
use alloy_primitives::{Address, B256, U256};
use serde_json::Value;
/// Отказ с именем непрошедшей проверки и, где есть, «ожидалось / получено». Принимает: окружение, текст проверки.
/// Возвращает: NoRoute «LLAMMA: не подтверждено — …».
fn bad(ctx: &Ctx, why: impl std::fmt::Display) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::NoRoute,
        format!("LLAMMA: не подтверждено — {why}"),
    )
}
pub(crate) fn terms(
    ctx: &Ctx,
    e: &Entry,
    target: Address,
    desired: Option<U256>,
) -> GatewayResult<Terms> {
    let s = llamma::shape(e).ok_or_else(|| bad(ctx, "запись пула не LLAMMA (shape)"))?;
    // Список сборок задан; хеш — заготовка (module_pin): в поручение — только из check_module (по коду на блоке).
    let module_hash = direct_module::configured(ctx, e.family.id).map(|_| module_pin::UNVERIFIED)?;
    if target.is_zero() {
        return Err(bad(ctx, "нулевой адрес модуля"));
    }
    let router = ctx.dex_addr("dex.router", e.family.id)?;
    if target != router {
        return Err(bad(
            ctx,
            format!("модуль: ожидалось {router} (dex.router), получено {target}"),
        ));
    }
    if desired == Some(U256::ZERO) {
        return Err(bad(ctx, "желаемый выход 0"));
    }
    Ok(Terms {
        index: s.index,
        pool: s.amm,
        pool_hash: s.runtime,
        target,
        module_hash,
        zero: s.coins[0],
        desired,
    })
}
/// Сверка модуля на блоке. Возвращает: условия с хешем, проверенным по коду (module_pin).
pub(crate) async fn check_module(ctx: &Ctx, e: &Entry, t: Terms, at: &Value) -> GatewayResult<Terms> {
    let s = llamma::shape(e).ok_or_else(|| bad(ctx, "запись пула не LLAMMA (shape)"))?;
    let ((), module_hash, factory, hash, tuple) = tokio::try_join!(
        llamma::check(ctx, e, at),
        direct_module::verified_hash(ctx, e.family.id, t.target, at),
        canonical(ctx, at, t.target, IModule::factoryCall {}),
        canonical(ctx, at, t.target, IModule::factoryHashCall {}),
        canonical(ctx, at, t.target, IModule::tupleRegistryCall {})
    )?;
    if factory != s.factory {
        return Err(bad(
            ctx,
            format!(
                "модуль factory(): ожидалось {}, получено {factory}",
                s.factory
            ),
        ));
    }
    let want = ctx
        .dex_text("dex.factory_runtime_hash", e.family.id)?
        .parse::<B256>()
        .ok();
    if want != Some(hash) {
        return Err(bad(
            ctx,
            format!(
                "модуль factoryHash(): ожидалось {want:?} (dex.factory_runtime_hash), получено {hash}"
            ),
        ));
    }
    let v2 = e.family.variant == Variant::Llamma(llamma::Registry::V2);
    if tuple != v2 {
        return Err(bad(
            ctx,
            format!("модуль tupleRegistry(): ожидалось {v2}, получено {tuple}"),
        ));
    }
    Ok(Terms { module_hash, ..t })
}
pub(super) async fn plan(
    ctx: &Ctx,
    s: &Step,
    payer: Address,
    height: u64,
    selection: Option<(Address, Option<U256>)>,
) -> GatewayResult<Plan> {
    let before = ctx.settings.generation();
    if !s.from_wallet || !s.to_wallet {
        return Err(bad(ctx, "шаг не из кошелька в кошелёк"));
    }
    let (target, desired) = selection.ok_or_else(|| bad(ctx, "способ исполнения не выбран"))?;
    let e = &s.entry;
    let o = &s.order;
    if let Some(w) = desired.filter(|w| *w < o.min_out) {
        return Err(bad(
            ctx,
            format!("желаемый выход {w} меньше минимума {}", o.min_out),
        ));
    }
    let terms = terms(ctx, e, target, desired)?;
    let h = white_state::head(ctx, &format!("{height:#x}")).await?;
    let at = h.selector();
    let terms = check_module(ctx, e, terms, &at).await?;
    let order = sim::Order {
        payer,
        target,
        input: o.token_in,
        output: o.token_out,
        amount: o.amount_in,
        minimum: o.min_out,
        wire: sim::Wire::Llamma(terms),
    };
    let end = U256::from(
        h.timestamp
            .to::<u64>()
            .checked_add(ctx.int("dex.deadline_s")?)
            .ok_or_else(|| bad(ctx, "срок: переполнение время блока + dex.deadline_s"))?,
    );
    let proof = terms.proof(&order, o.min_out, end);
    sim::measure(ctx, h, order, true).await?;
    let grant = dagrow::allowance(ctx, o.token_in, payer, target, &at).await?;
    let approvals = approve::fork_exact(ctx, o.token_in, target, Some(grant), o.amount_in)?;
    if ctx.settings.generation() != before {
        return Err(crate::venues::bsc_dex::settings_epoch::moved(ctx));
    }
    let mut plan = Plan::new(
        ctx,
        (approvals, target, payer),
        o.token_out,
        vec![],
        o.min_out,
        end,
    )?;
    plan.set_direct_market(DirectCall::Llamma(std::sync::Arc::new(proof)));
    Ok(plan)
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
            .ok_or_else(|| bad(ctx, "срок: переполнение время + dex.deadline_s"))?,
    );
    let wire = sim::Order {
        payer,
        target,
        input: order.token_in,
        output: order.token_out,
        amount: order.amount_in,
        minimum: order.min_out,
        wire: sim::Wire::Llamma(terms),
    };
    Ok((
        approve::fork_exact(ctx, order.token_in, target, None, order.amount_in)?,
        target,
        terms.proof(&wire, order.min_out, end).data(),
    ))
}
