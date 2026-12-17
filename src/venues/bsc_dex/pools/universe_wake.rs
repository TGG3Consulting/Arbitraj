//! Файл: venues/bsc_dex/pools/universe_wake.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX, 4.1.2 проекта «Пробуждение спящих») — одна подписка logs по темам
//! добавления ликвидности всех подключённых видов (events::liquidity_topics — те же темы, что у мелких пулов рынка:
//! Mint V2/V3/Algebra/Solidly, ModifyLiquidity V4/Infinity CL, Mint Bin, AddLiquidity Curve/Saddle, PoolBalanceChanged
//! Balancer и др.) БЕЗ фильтра адреса. Событие → поиск спящего пула по ключу (universe_store sleeping: адрес источника
//! события; PoolId из topics[1] — V4/Infinity; адрес из topics[1] — Balancer V3 и др.; первые 20 байт topics[1] — poolId
//! Balancer V2) одним чтением universe.sqlite по ключу → найденные — в канал найденного: предотбор заново и, если
//! пул вырос, подключение (universe_live.rs). Пул, уже прошедший предотбор, из спящих снимается (universe_live.rs).
//! Темы, которые у вида — не добавление ликвидности (обмены и переводы: Bancor Conversion/TokensTraded, Mint Club
//! Transfer, Rubicon, Carbon, Umbrae — их «темы ликвидности» рынка будят пул на каждой сделке), не берутся: поток без
//! фильтра адреса был бы потоком всех сделок сети. Факт потока (Г-10, node-facts п. 3): Mint V2 + V3 за 1 000 блоков —
//! BSC 368 + 171 (≈ 1,2 события/с), Base 15 + 832, Ethereum 73 + 700. Источник событий — как у пулов
//! (bsc.pool_events_source: WebSocket или общая лента — Link::open). Изменение dex.* или источника — подписка
//! пересобирается; обрыв — пауза venue.ws_reconnect_pause_ms и заново.
//! Кто вызывает: pools/universe_live.rs (задача сеанса).
//! От чего зависит: node/source.rs (Link), pools/{events, families, universe_store, listen}.rs, settings_wait.rs.
//! Настройки: venue.ws_reconnect_pause_ms, bsc.pool_events_source [bsc_dex].

use std::time::Duration;

use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256};
use serde_json::json;
use tokio::sync::mpsc;

use crate::storage::journal::Level;

use super::super::node::source::Link;
use super::family_variant::Variant;
use super::listen::Pools;
use super::universe_store::{self as store, UniPool};

/// Темы добавления ликвидности подключённых видов (см. шапку: без тем-обменов). Ошибок нет.
pub fn topics(p: &Pools) -> Vec<B256> {
    let skip = |v: Variant| {
        v.umbrae()
            || matches!(v, Variant::BancorLegacy | Variant::BancorV3 | Variant::MintClub | Variant::RubiconClassic | Variant::Carbon)
    };
    let mut t: Vec<B256> = super::families::all(&p.ctx)
        .into_iter()
        .filter(|f| super::families::classify(&p.ctx, f.id).is_ok() && !skip(f.variant))
        .flat_map(super::events::liquidity_topics)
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
    k.dedup();
    k
}

/// Работает до отмены (см. шапку). Принимает: Pools вселенной, канал найденного. Ошибок нет: причины — в журнал.
pub async fn run(p: Pools, found: mpsc::Sender<Vec<UniPool>>, woken: impl Fn(usize) + Send + Sync) {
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
            why = session(&p, &t, &found, &woken) => why,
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

/// Одна подписка до обрыва. Возвращает: причину конца. Ошибок нет.
async fn session(p: &Pools, topics: &[B256], found: &mpsc::Sender<Vec<UniPool>>, woken: &(impl Fn(usize) + Send + Sync)) -> String {
    let conn = match Link::open(&p.ctx, &p.feed, &p.heads, &p.out, "universe-wake").await {
        Ok(c) => c,
        Err(e) => return e.message,
    };
    let mut sub = match conn.subscribe(json!(["logs", { "topics": [topics] }])).await {
        Ok(s) => s,
        Err(e) => return e.message,
    };
    while let Some(raw) = sub.rx.recv().await {
        let Ok(log) = serde_json::from_str::<Log>(raw.get()) else {
            continue;
        };
        if log.removed {
            continue;
        }
        let mut pools = Vec::new();
        for k in keys(&log) {
            match store::sleeping(&p.ctx, &k).await {
                Ok(list) => pools.extend(list),
                Err(e) => p.ctx.log(Level::Warn, super::universe::KIND, e.message, None).await,
            }
        }
        if pools.is_empty() {
            continue;
        }
        woken(pools.len());
        if found.send(pools).await.is_err() {
            return "служба вселенной остановлена".into();
        }
    }
    conn.end_reason().unwrap_or_else(|| "подписка закрыта".into())
}
