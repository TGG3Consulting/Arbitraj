//! BFactory's only CREATE is new BPool(). The contract nonce enumerates them all.
//! Persist finalized registry pages, revisit mutable token sets, and expose the live tail.
//! За проход дочитывается не больше dex.load_batch номеров; остаток — Extra.behind и заметка, factory_scan.rs
//! повторяет проход через dex.verify_retry_s, пока реестр не догнан.
use super::{
    balancer_v1::{self as b, IBPool},
    families::{self, Family},
    family_variant::Variant,
    stable_list::{self, Extra},
    verify::{Candidate, Verdict},
};
use crate::{
    core::types::PoolRef,
    gateway::errors::{ErrorCode, GatewayResult},
    storage::venue_state,
    venues::bsc_dex::{
        ctx::Ctx,
        node::{call, rpc},
    },
};
use alloy_primitives::{Address, U64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
const KIND: &str = "balancer_v1_directory";

#[derive(Clone, Serialize, Deserialize)]
struct Row {
    pool: Address,
    tokens: Vec<Address>,
    finalized: bool,
    /// Строка не разобрана (не BPool фабрики, монет больше 8, ответ не по ABI): причина. Такая строка держит место
    /// своего nonce (курсор каталога идёт дальше), монет не даёт и не перечитывается. None — строка разобрана.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skipped: Option<String>,
}
#[derive(Default, Serialize, Deserialize)]
struct Directory {
    pools: Vec<Row>,
    mutable_cursor: usize,
}

async fn nonce(ctx: &Ctx, factory: Address, at: &Value) -> GatewayResult<u64> {
    let n: U64 = rpc::call(ctx, "eth_getTransactionCount", json!([factory, at])).await?;
    Ok(n.to::<u64>())
}
/// Разбор строки одного пула: isBPool, getCurrentTokens, isFinalized. Ошибки: Internal (bad) — не BPool фабрики или
/// монет больше 8; BadResponse — ответ не по ABI.
fn row(
    ctx: &Ctx,
    pool: Address,
    v: &[Result<alloy_primitives::Bytes, String>],
) -> GatewayResult<Row> {
    // Откат вызова у одного пула — его строка, не вся пачка.
    let ok = |i: usize| {
        v[i].as_ref()
            .map_err(|e| ctx.err(ErrorCode::BadResponse, e.clone()))
    };
    if !call::decode::<IBPool::isBPoolCall>(ok(0)?)? {
        return Err(b::bad(ctx));
    }
    let tokens = call::decode::<IBPool::getCurrentTokensCall>(ok(1)?)?;
    let finalized = call::decode::<IBPool::isFinalizedCall>(ok(2)?)?;
    if tokens.len() > 8 {
        return Err(b::bad(ctx));
    }
    Ok(Row {
        pool,
        tokens,
        finalized,
        skipped: None,
    })
}
/// Строки каталога по пулам на блоке `at`. Принимает: окружение, фабрику, пулы, блок. Возвращает: по строке на пул —
/// плохая строка (откат вызова, не BPool, ответ не по ABI) не останавливает каталог: Err с адресом и причиной.
/// Ошибки: узел (пачка Multicall3 без ответа), не задана dex.multicall3 / dex.load_batch.
async fn rows(
    ctx: &Ctx,
    factory: Address,
    pools: &[Address],
    at: &Value,
) -> GatewayResult<Vec<Result<Row, String>>> {
    let mut requests = Vec::with_capacity(pools.len() * 3);
    for &pool in pools {
        requests.extend([
            b::data(factory, IBPool::isBPoolCall { pool }),
            b::data(pool, IBPool::getCurrentTokensCall {}),
            b::data(pool, IBPool::isFinalizedCall {}),
        ]);
    }
    let raw = b::individual(ctx, &requests, at).await?;
    Ok(pools
        .iter()
        .zip(raw.chunks_exact(3))
        .map(|(&pool, v)| row(ctx, pool, v).map_err(|e| format!("BPool {pool:#x}: {}", e.message)))
        .collect())
}
async fn family(
    ctx: &Ctx,
    f: &Family,
    coins: &HashMap<Address, String>,
    quotes: &[Address],
    extra: &mut Extra,
) -> GatewayResult<()> {
    let at = super::nami::block(ctx, "finalized").await?;
    let head = super::nami::block(ctx, "latest").await?;
    let factory = b::factory(ctx, f, &at).await?;
    b::factory(ctx, f, &head).await?;
    let (final_nonce, live_nonce) =
        tokio::try_join!(nonce(ctx, factory, &at), nonce(ctx, factory, &head))?;
    if live_nonce < final_nonce || final_nonce == 0 {
        return Err(b::bad(ctx));
    }
    let key = format!(
        "{}:{}:{factory:#x}:{}",
        ctx.chain_id().ok_or_else(|| b::bad(ctx))?,
        f.id,
        ctx.dex_text("dex.factory_runtime_hash", f.id)?
    );
    let db = ctx.journal.db();
    let err = |s: String| ctx.err(ErrorCode::Internal, format!("Balancer V1 registry: {s}"));
    let mut directory: Directory = match venue_state::load(db, ctx.place.id, KIND, &key)
        .await
        .map_err(|e| err(e.to_string()))?
    {
        Some(s) => serde_json::from_str(&s).map_err(|e| err(e.to_string()))?,
        None => Directory::default(),
    };
    let begin = 1 + directory.pools.len() as u64;
    if begin > final_nonce {
        return Err(b::bad(ctx));
    }
    let width = super::load_batch::batch(ctx)?.min(1024);
    let fresh: Vec<_> = (begin..final_nonce)
        .take(width)
        .map(|i| factory.create(i))
        .collect();
    let mutable: Vec<_> = directory
        .pools
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.finalized)
        .map(|(i, _)| i)
        .collect();
    let revisit: Vec<_> = if mutable.is_empty() {
        vec![]
    } else {
        (0..width.min(mutable.len()))
            .map(|k| mutable[(k + directory.mutable_cursor) % mutable.len()])
            .collect()
    };
    // Не догнал: номеров фабрики до finalized больше, чем дочитано за проход (width = dex.load_batch) — признак
    // «не догнал» и повтор прохода через dex.verify_retry_s (factory_scan.rs).
    let behind = (final_nonce - begin) as usize - fresh.len();
    if behind > 0 {
        extra.behind += behind;
        extra.notes.push(format!(
            "{}: реестр BFactory не догнан — дочитано {} из {} номеров, осталось {behind}; повтор через dex.verify_retry_s",
            f.title,
            fresh.len(),
            final_nonce - begin
        ));
    }
    let mut changes = fresh.clone();
    changes.extend(revisit.iter().map(|&i| directory.pools[i].pool));
    if !changes.is_empty() {
        let mut updated = rows(ctx, factory, &changes, &at).await?.into_iter();
        // Новая плохая строка: место nonce занято строкой-пропуском, адрес — в заметке; курсор идёт дальше.
        for (row, &pool) in updated.by_ref().take(fresh.len()).zip(&fresh) {
            directory.pools.push(row.unwrap_or_else(|why| {
                extra.notes.push(format!("{}: {why} — пропущен", f.id));
                Row {
                    pool,
                    tokens: Vec::new(),
                    finalized: true,
                    skipped: Some(why),
                }
            }));
        }
        // Перечитанная изменяемая строка не разобралась — остаётся прежняя, причина в заметке.
        for (&i, row) in revisit.iter().zip(updated) {
            match row {
                Ok(row) => directory.pools[i] = row,
                Err(why) => extra
                    .notes
                    .push(format!("{}: {why} — оставлена прежняя строка", f.id)),
            }
        }
        if !mutable.is_empty() {
            directory.mutable_cursor = (directory.mutable_cursor + revisit.len()) % mutable.len();
        }
        venue_state::save(
            db,
            ctx.place.id,
            KIND,
            &key,
            serde_json::to_string(&directory).map_err(|e| err(e.to_string()))?,
        )
        .await
        .map_err(|e| err(e.to_string()))?;
    }
    // The volatile tail never enters the finalized cursor. A reorg rederives it by nonce.
    let recent: Vec<_> = (final_nonce..live_nonce)
        .map(|i| factory.create(i))
        .collect();
    let mut current = Vec::with_capacity(recent.len());
    for row in rows(ctx, factory, &recent, &head).await? {
        match row {
            Ok(row) => current.push(row),
            Err(why) => extra.notes.push(format!("{}: {why} — пропущен", f.id)),
        }
    }
    extra.calls += (recent.len() + changes.len()) * 3 + 2;
    for r in directory.pools.iter().chain(&current) {
        for row in stable_list::candidates(f.id, r.pool, &r.tokens, coins, quotes) {
            extra.found.entry(row.base).or_default().push(row);
        }
    }
    Ok(())
}
pub(super) async fn scan(ctx: &Ctx, coins: &HashMap<Address, String>, quotes: &[Address]) -> Extra {
    let mut extra = Extra::default();
    for f in families::all(ctx) {
        if f.variant == Variant::BalancerV1
            && families::classify(ctx, f.id).is_ok()
            && let Err(e) = Box::pin(family(ctx, f, coins, quotes, &mut extra)).await
        {
            extra.notes.push(e.message);
            extra.no_answer += 1;
        }
    }
    extra
}
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    let Ok(pool) = c.pool.parse::<Address>() else {
        return Verdict::Rejected("Balancer V1: неверный адрес BPool".into());
    };
    let result: GatewayResult<PoolRef> = async {
        let at = super::nami::block(ctx, "latest").await?;
        let s = b::load(ctx, c.family, pool, &at).await?;
        let (token0, token1) = super::discover::sorted(c.coin, c.quote);
        if token0 == token1
            || ![token0, token1]
                .iter()
                .all(|t| s.assets.iter().any(|a| a.token == *t))
        {
            return Err(b::bad(ctx));
        }
        Ok(PoolRef::Multi {
            contract: pool,
            token0,
            token1,
        })
    }
    .await;
    match result {
        Ok(r) => Verdict::Taken(Box::new(super::verify_woo::found(c, r))),
        Err(e) if e.code == ErrorCode::NotApplicable => Verdict::Rejected(e.message),
        Err(e) => Verdict::Failed(e.message),
    }
}
