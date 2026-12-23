use super::{
    ambient::{self, bad},
    ambient_directory,
    ambient_order::{self, Words},
    families::Family,
    ladder_counter,
    order_fit, order_read::{self, Reading, Rider},
    pool_note,
    registry::Registry,
};
use crate::{
    core::types::{
        LadderPoint, PoolRef, PoolState,
        ambient::{Market, State},
    },
    gateway::errors::GatewayResult,
    venues::bsc_dex::{ctx::Ctx, tokens::Tokens},
};
use alloy_primitives::{Address, U256};
use serde_json::Value;
async fn levels(
    ctx: &Ctx,
    impact: Address,
    m: Market,
    buy: bool,
    sizes: &[U256],
    rider: &mut Rider,
    at: &Value,
) -> GatewayResult<(Vec<LadderPoint>, Option<U256>)> {
    let requests: Vec<_> = sizes
        .iter()
        .filter_map(|&q| Some((q, ambient::source(impact, m, buy, true, q)?)))
        .collect();
    let calls: Vec<_> = requests.iter().map(|(_, v)| v.clone()).collect();
    let data = rider.ride(ctx, &calls, at).await?;
    if data.len() != requests.len() {
        return Err(bad(ctx));
    }
    let mut points = Vec::new();
    let mut partial = Vec::new();
    for ((asked, _), row) in requests.into_iter().zip(data) {
        if let Ok(raw) = row
            && let Some(p) = ambient::decode(&raw, buy)
            && p.amount_in <= asked
        {
            if p.amount_in < asked {
                partial.push((asked, p.amount_in, p.amount_out));
            }
            points.push(p)
        }
    }
    points.sort_unstable_by_key(|p| p.amount_in);
    if points
        .windows(2)
        .any(|w| w[0].amount_in == w[1].amount_in && w[0].amount_out != w[1].amount_out)
    {
        return Err(bad(ctx));
    }
    points.dedup_by_key(|p| p.amount_in);
    let cap = points.last().and_then(|last| {
        partial
            .into_iter()
            .filter(|(_, spent, net)| (*spent, *net) == (last.amount_in, last.amount_out))
            .map(|(asked, _, _)| asked)
            .max()
    });
    Ok((points, cap))
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn load(
    ctx: &Ctx,
    t: &Tokens,
    reg: &Registry,
    f: &Family,
    reference: &PoolRef,
    pair: (Address, Address),
    counter: Address,
    head: crate::venues::bsc_dex::quote::white_state::Head,
) -> GatewayResult<PoolState> {
    let PoolRef::Singleton { manager, id } = reference else {
        return Err(bad(ctx));
    };
    let stamp = reg.ambient_stamp(head.number.to(), head.hash);
    let at = &head.selector();
    let r = match ambient::bind(ctx, f, at).await {
        Ok(r) => r,
        Err(e) => {
            // Остановка площадки — причиной на экране; снимет её первое удачное чтение (каждый блок).
            if let Some(why) = ambient::halted(&e) {
                pool_note::set(ctx, reference, pool_note::HALT, 0, why.to_string());
            }
            return Err(e);
        }
    };
    pool_note::clear(ctx, reference, pool_note::HALT);
    let wrapped = ctx.addr("dex.native_wrapped")?;
    if r.dex != *manager {
        return Err(bad(ctx));
    }
    let m = ambient_directory::resolve(ctx, f, r.dex, *id, pair)?;
    ambient::market(ctx, r, m, at).await?;
    let coins = m.tokens(wrapped).ok_or_else(|| bad(ctx))?;
    let pos = coins
        .iter()
        .position(|a| *a == counter)
        .ok_or_else(|| bad(ctx))?;
    let (buys, mut sells) = tokio::try_join!(
        ladder_counter::amounts(ctx, t, reg, f.id, counter),
        ladder_counter::amounts(ctx, t, reg, f.id, coins[1 - pos])
    )?;
    // Решение 581 (Б1): перед сделкой слова формулы едут в eth_call лесенки (pools/ambient_order.rs).
    let bg = order_read::background(reg, reference);
    let mut words = Words::ask(ctx, r.dex, bg.as_deref());
    let buy = levels(ctx, r.impact, m, pos == 0, &buys, &mut words.rider, at).await?;
    words.more(r.dex, m.id());
    sells.extend(buy.0.iter().map(|p| p.amount_out));
    sells.sort_unstable();
    sells.dedup();
    let sell = levels(ctx, r.impact, m, pos != 0, &sells, &mut words.rider, at).await?;
    let [(a, pa), (b, pb)] = if pos == 0 { [buy, sell] } else { [sell, buy] };
    let state = State {
        stamp,
        module: ctx
            .dex_addr("dex.router", f.id)
            .ok()
            .filter(|a| !a.is_zero()),
        dex: r.dex,
        market: m,
        wrapped,
        impact: r.impact,
        levels: [a, b],
        partial_cap: [pa, pb],
        formula: None,
        exact: [false; 2],
        proven: [0; 2],
    };
    // Решение 581 (этап 2): по тем же точкам — доказательство calcImpact формулой (pools/ambient_formula.rs).
    let state = match order_read::mode() {
        Reading::Full => {
            let s = super::ambient_formula::proved(ctx, at, state).await;
            let min_out = super::super::quote::side_fit::min_units(ctx).unwrap_or_default();
            let (all, mark, holds) = ambient_order::fit(&s, super::ambient_formula::width(ctx).unwrap_or_default(), min_out);
            order_fit::check(ctx, f.id, reference, [buys.len(), sells.len()], all, mark, holds).await;
            s
        }
        Reading::Order => words.attach(ctx, bg.as_deref(), state),
        Reading::Off => state,
    };
    Ok(PoolState::Ambient(Box::new(state)))
}
