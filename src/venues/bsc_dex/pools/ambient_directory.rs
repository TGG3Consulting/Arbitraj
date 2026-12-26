//! GraphCache publishes physical keys. Any key, including one discovered from explicit indices,
//! must resolve to an initialized market in the selected singleton on the current canonical head.
#[path = "ambient_hints.rs"]
mod graphcache;
use graphcache::hints;
use super::{
    ambient::{self, bad},
    balancer_v1::individual,
    families::{self, Family},
    stable_list::{self, Extra},
    verify::{Candidate, Verdict},
};
use crate::{
    core::types::{PoolRef, ambient::Market},
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::ctx::Ctx,
};
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, U256};
use std::collections::{HashMap, HashSet};

pub(crate) type Keys = HashMap<(u64, Address, B256), Market>;
/// Этап 2г DEX ↔ DEX: физические ключи GraphCache (тот же запрос, что у scan) — для universe_ambient.rs.
pub(super) async fn index_keys(ctx: &Ctx, f: &Family, chain: u64) -> GatewayResult<Vec<Market>> {
    hints(ctx, f, chain).await
}
fn indices(ctx: &Ctx, f: &Family) -> Vec<U256> {
    ctx.dex_list("dex.ambient_pool_indices", f.id)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s.trim().parse().ok())
        .collect()
}
fn pairs(a: Address, b: Address, w: Address) -> Vec<[Address; 2]> {
    if a == b || a.is_zero() || b.is_zero() {
        return vec![];
    }
    let mut out = vec![[a.min(b), a.max(b)]];
    if a == w || b == w {
        out.push([Address::ZERO, if a == w { b } else { a }]);
    }
    out
}
pub(crate) fn resolve(
    ctx: &Ctx,
    f: &Family,
    dex: Address,
    id: B256,
    pair: (Address, Address),
) -> GatewayResult<Market> {
    let chain = chain_id(ctx)?;
    let w = ctx.addr("dex.native_wrapped")?;
    let allowed = pairs(pair.0, pair.1, w);
    if let Some(m) = ctx
        .index
        .with(|s| s.ambient.get(&(chain, dex, id)).copied())
        && m.id() == id
        && allowed.contains(&[m.base, m.quote])
    {
        return Ok(m);
    }
    for index in indices(ctx, f) {
        for &[base, quote] in &allowed {
            let m = Market { base, quote, index };
            if m.id() == id {
                return Ok(m);
            }
        }
    }
    // Этап 2г (суды С-2г-1 Б1, С-2г-2): ключ, неизвестный рынку, — из карты вселенной только в окружении вселенной.
    let own = super::universe_ambient::known(ctx.universe, chain, dex, id);
    own.filter(|m| m.id() == id && allowed.contains(&[m.base, m.quote])).ok_or_else(|| bad(ctx))
}
pub(super) async fn scan(
    ctx: &Ctx,
    coins: &HashMap<Address, String>,
    quotes: &[Address],
    extra: &mut Extra,
) {
    for f in families::all(ctx)
        .into_iter()
        .filter(|f| f.variant.ambient())
    {
        if let Err(e) = scan_family(ctx, f, coins, quotes, extra).await {
            // Обмен остановлен площадкой — не сбой узла: весь поиск по фабрикам не повторяется (решение 687).
            match ambient::halted(&e) {
                Some(why) => extra.notes.push(why.into()),
                None => extra.fail(None, e),
            }
        }
    }
}
async fn scan_family(
    ctx: &Ctx,
    f: &Family,
    coins: &HashMap<Address, String>,
    quotes: &[Address],
    extra: &mut Extra,
) -> GatewayResult<()> {
    let block = super::nami::block(ctx, "latest").await?;
    let r = ambient::bind(ctx, f, &block).await?;
    let chain = chain_id(ctx)?;
    let wrapped = ctx.addr("dex.native_wrapped")?;
    let mut candidates = HashSet::new();
    if let Ok(v) = hints(ctx, f, chain).await {
        candidates.extend(v)
    } else {
        extra.notes.push(format!(
            "{}: индексатор недоступен, проверяются сохранённые пары и заданные индексы",
            f.id
        ))
    }
    candidates.extend(ctx.index.with(|s| {
        s.ambient
            .iter()
            .filter(|((c, d, _), _)| *c == chain && *d == r.dex)
            .map(|(_, m)| *m)
            .collect::<Vec<_>>()
    }));
    for index in indices(ctx, f) {
        for a in coins.keys() {
            for b in quotes {
                for [base, quote] in pairs(*a, *b, wrapped) {
                    candidates.insert(Market { base, quote, index });
                }
            }
        }
    }
    let mut rows: Vec<_> = candidates
        .into_iter()
        .filter_map(|m| {
            let tokens = m.tokens(wrapped)?;
            let wanted = (coins.contains_key(&tokens[0]) && quotes.contains(&tokens[1]))
                || (coins.contains_key(&tokens[1]) && quotes.contains(&tokens[0]));
            wanted.then_some((m, tokens))
        })
        .collect();
    rows.sort_unstable_by_key(|(m, _)| (m.base, m.quote, m.index));
    for group in rows.chunks(super::load_batch::batch(ctx)?) {
        let calls: Vec<_> = group
            .iter()
            .map(|(m, _)| ambient::params(r.query, *m))
            .collect();
        let values = individual(ctx, &calls, &block).await?;
        if values.len() != group.len() {
            return Err(bad(ctx));
        }
        extra.calls += calls.len();
        for ((m, tokens), v) in group.iter().zip(values) {
            let Ok(raw) = v else {
                extra.no_answer += 1;
                continue;
            };
            if !ambient::ICroc::queryPoolParamsCall::abi_decode_returns(&raw)
                .is_ok_and(|p| p.schema == 1 && p.tickSize != 0)
            {
                continue;
            }
            let id = m.id();
            ctx.index.with(|s| s.ambient.insert((chain, r.dex, id), *m));
            for item in stable_list::candidates(f.id, id, tokens, coins, quotes) {
                extra.found.entry(item.base).or_default().push(item);
            }
        }
    }
    Ok(())
}
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    let checked = async {
        let id = c.pool.parse::<B256>().map_err(|_| bad(ctx))?;
        let block = super::nami::block(ctx, "latest").await?;
        let r = ambient::bind(ctx, c.family, &block).await?;
        let m = resolve(ctx, c.family, r.dex, id, (c.coin, c.quote))?;
        ambient::market(ctx, r, m, &block).await?;
        Ok::<_, crate::gateway::errors::GatewayError>(PoolRef::Singleton { manager: r.dex, id })
    }
    .await;
    match checked {
        Ok(r) => Verdict::Taken(Box::new(super::verify_woo::found(c, r))),
        Err(e) if e.code == ErrorCode::QuoteMismatch => Verdict::Rejected(e.message),
        Err(e) => Verdict::Failed(e.message),
    }
}

/// Что делает: chainId площадки или ошибка «не задана dex.evm_chain_id» (поле setting — для повтора, когда зададут;
/// аудит пулов Base/Ethereum, fix3). Принимает: окружение. Возвращает: chainId. Ошибки: NotConfigured.
fn chain_id(ctx: &Ctx) -> crate::gateway::errors::GatewayResult<u64> {
    let name = super::super::ctx_chain::NAME;
    ctx.chain_id().ok_or_else(|| {
        ctx.tag(crate::gateway::errors::GatewayError::not_set(
            None,
            name,
            format!("Ambient: не задана настройка {name} — chainId площадки {}", ctx.place.id),
        ))
    })
}
