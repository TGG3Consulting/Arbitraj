//! Файл: venues/bsc_dex/pools/universe_wake.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX, 4.1.2 проекта «Пробуждение спящих»; суд по review-2c Б1, Н2) — одна
//! подписка logs БЕЗ фильтра адреса по темам ТОЛЬКО добавления ликвидности подключённых видов (universe_wake_topics.rs:
//! Mint V2/V3/Algebra/Solidly, ModifyLiquidity V4/Infinity CL, Mint Bin, AddLiquidity Curve/Saddle/Basin/Uniswap V1,
//! LOG_JOIN Balancer V1, BuyShares DODO, DepositedToBins LB и др.; тем обмена и Sync нет — сторож
//! tests/dexdex_universe_wake.rs; Metric, Bancor, Carbon, Mint Club, Rubicon, Umbrae — без пробуждения). Событие →
//! спящие пулы по ключам лога (keys: адрес источника; topics[1] как PoolId — V4/Infinity, как адрес — Balancer V3, его
//! первые 20 байт — poolId Balancer V2) ОДНИМ обращением к universe.sqlite (Н2) → в СВОЙ канал пробуждения
//! (universe_live.rs читает его после канала найденного — поиск новых пулов идёт первым); канал полон — ключи спящих
//! откладываются (universe_wake_defer.rs: без повторов, предел — PENDING_MAX; список — Universe.wake_later, переживает
//! пересборку сеанса и смену настроек) и разбираются по порядку (drain), когда в канале есть место (раньше новых
//! событий); ключи снимаются только после отправки. Сверх предела, а также при сбое чтения uni_sleep ключ не берётся —
//! счётчик UniStatus.wake_dropped; такой пул оценит следующее событие добавления ликвидности (проход волн его не
//! подбирает: волна 2 идёт от места чтения).
//! Факт потока (Г-10, node-facts п. 3): Mint V2 + V3 за 1 000 блоков — BSC 368 + 171 (≈ 1,2 события/с), Base 15 + 832,
//! Ethereum 73 + 700. Источник событий — как у пулов (bsc.pool_events_source: WebSocket или лента-последователь —
//! Link::open). Изменение dex.* или источника — подписка пересобирается; обрыв — пауза venue.ws_reconnect_pause_ms.
//! Кто вызывает: pools/universe_live.rs (задача сеанса).
//! От чего зависит: node/source.rs (Link), pools/{universe_wake_topics, universe_wake_defer, families, universe_store,
//! listen}.rs,
//! settings_wait.rs.
//! Настройки: venue.ws_reconnect_pause_ms, bsc.pool_events_source [bsc_dex].

use std::time::Duration;

use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256};
use serde_json::json;
use tokio::sync::mpsc;

use crate::storage::journal::Level;

use super::super::node::source::Link;
use super::listen::Pools;
use super::universe_store::{self as store, UniPool};
use super::super::ctx::Ctx;
use super::universe_wake_defer::Later;

/// Темы пробуждения подключённых видов (universe_wake_topics.rs). Ошибок нет.
pub fn topics(p: &Pools) -> Vec<B256> {
    let mut t: Vec<B256> = super::families::all(&p.ctx)
        .into_iter()
        .filter(|f| super::families::classify(&p.ctx, f.id).is_ok())
        .flat_map(super::universe_wake_topics::of)
        .collect();
    t.sort();
    t.dedup();
    t
}

/// Ключи спящего для лога (см. шапку): адрес источника, topics[1] как PoolId, как адрес и как начало poolId. Ошибок нет.
pub fn keys(log: &Log) -> Vec<String> {
    let mut k = vec![format!("{:#x}", log.inner.address)];
    if let Some(t) = log.topics().get(1) {
        k.push(format!("{t:#x}"));
        k.push(format!("{:#x}", Address::from_word(*t)));
        k.push(format!("{:#x}", Address::from_slice(&t[..20])));
    }
    k.sort();
    k.dedup();
    k
}

/// Работает до отмены (см. шапку). Принимает: Pools вселенной, канал пробуждения, (отложенные ключи вселенной, предел,
/// ключей за один разбор), счётчик (разбужено, не взято, ждёт). Ошибок нет: причины — в журнал.
pub async fn run(
    p: Pools,
    found: mpsc::Sender<Vec<UniPool>>,
    (later, cap, step): (Later, usize, usize),
    woken: impl Fn(usize, usize, usize) + Send + Sync,
) {
    lock(&later).set_cap(cap);
    let mut changes = p.ctx.watch(vec!["dex.".into(), "bsc.pool_events_source".into()]);
    loop {
        let t = topics(&p);
        if t.is_empty() {
            if changes.next_batch().await.is_none() {
                return;
            }
            continue;
        }
        let why = tokio::select! {
            why = session(&p, &t, &found, (&later, step), &woken) => why,
            c = changes.next_batch() => match c {
                None => return,
                Some(_) => continue,
            },
        };
        let msg = format!("вселенная DEX ↔ DEX, пробуждение спящих: {why}");
        p.ctx.log(Level::Warn, super::universe::KIND, msg, None).await;
        let read = || p.ctx.int("venue.ws_reconnect_pause_ms");
        let Some(ms) = super::super::settings_wait::until_ok(&p.ctx, "Пробуждение спящих пулов вселенной", "venue.ws", read).await
        else {
            return;
        };
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

/// Одна подписка до обрыва: сначала — отложенные (когда в канале есть место), затем — новые события. Возвращает:
/// причину конца. Ошибок нет.
async fn session(
    p: &Pools,
    topics: &[B256],
    found: &mpsc::Sender<Vec<UniPool>>,
    (later, step): (&Later, usize),
    woken: &(impl Fn(usize, usize, usize) + Send + Sync),
) -> String {
    let conn = match Link::open(&p.ctx, &p.feed, &p.heads, &p.out, "universe-wake").await {
        Ok(c) => c,
        Err(e) => return e.message,
    };
    let mut sub = match conn.subscribe(json!(["logs", { "topics": [topics] }])).await {
        Ok(s) => s,
        Err(e) => return e.message,
    };
    loop {
        tokio::select! {
            biased;
            r = drain(&p.ctx, later, step, found), if !lock(later).is_empty() => match r {
                Some((n, lost)) => woken(n, lost, lock(later).len()),
                None => return "служба вселенной остановлена".into(),
            },
            raw = sub.rx.recv_own() => {
                let Some(raw) = raw else { break };
                let Ok(log) = serde_json::from_str::<Log>(raw.get()) else { continue };
                // Реорг (removed) — не пробуждение.
                if log.removed {
                    continue;
                }
                let Ok(pools) = sleeping(&p.ctx, keys(&log)).await else { continue };
                if pools.is_empty() {
                    continue;
                }
                let n = pools.len();
                // Отложенные ждут — новые встают за ними (порядок прихода).
                let waiting = !lock(later).is_empty();
                let back = if waiting { Err(mpsc::error::TrySendError::Full(pools)) } else { found.try_send(pools) };
                match back {
                    Ok(()) => woken(n, 0, 0),
                    Err(mpsc::error::TrySendError::Full(pools)) => {
                        let mut l = lock(later);
                        let lost = l.push(pools.iter().map(UniPool::sleep_key));
                        woken(0, lost, l.len());
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => return "служба вселенной остановлена".into(),
                }
            }
        }
    }
    conn.end_reason().unwrap_or_else(|| "подписка закрыта".into())
}

/// Разбор отложенных (П2): ждёт места в канале, читает спящих первых до `step` ключей одним чтением uni_sleep, отправляет
/// и только потом снимает ключи со списка — прерванный разбор (смена настроек, пересборка сеанса) ничего не теряет.
/// Возвращает: (отправлено пулов, ключей снято без отправки — сбой чтения базы); None — канал закрыт. Ошибок нет.
pub async fn drain(ctx: &Ctx, later: &Later, step: usize, found: &mpsc::Sender<Vec<UniPool>>) -> Option<(usize, usize)> {
    let permit = found.reserve().await.ok()?;
    let keys = lock(later).peek(step);
    let (n, lost) = match sleeping(ctx, keys.clone()).await {
        Ok(pools) if pools.is_empty() => (0, 0),
        Ok(pools) => {
            let n = pools.len();
            permit.send(pools);
            (n, 0)
        }
        Err(()) => (0, keys.len()),
    };
    lock(later).take(keys.len());
    Some((n, lost))
}

/// Замок отложенных (отравленный — берётся как есть). Ошибок нет.
fn lock(l: &Later) -> std::sync::MutexGuard<'_, super::universe_wake_defer::Deferred> {
    l.lock().unwrap_or_else(|e| e.into_inner())
}

/// Спящие по ключам одним чтением uni_sleep. Ошибки: сбой базы — в журнал, Err(()).
async fn sleeping(ctx: &Ctx, keys: Vec<String>) -> Result<Vec<UniPool>, ()> {
    match store::sleeping(ctx, keys).await {
        Ok(list) => Ok(list),
        Err(e) => {
            ctx.log(Level::Warn, super::universe::KIND, e.message, None).await;
            Err(())
        }
    }
}
