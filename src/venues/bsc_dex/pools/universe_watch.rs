//! Файл: venues/bsc_dex/pools/universe_watch.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.4 проекта «наблюдатели новых пулов» — Г-8) — новые пулы вселенной
//! в реальном времени: одна подписка logs на события создания ВСЕХ источников хвоста (universe_tail.rs sources — адреса
//! фабрик и менеджеров массивом, topic0 массивом) БЕЗ фильтра по токену (любая пара — С3; у рынка created.rs фильтрует по
//! монетам подписки и встречному токену). Событие → пул (universe_tail.rs resolve — тот же разбор) → SQLite (источник
//! «хвост») → канал найденного (предотбор и подключение — universe_live.rs). Источник событий — как у пулов
//! (bsc.pool_events_source: WebSocket или общая лента квитанций — Link::open). Изменение dex.* или источника — подписка
//! пересобирается; обрыв — пауза venue.ws_reconnect_pause_ms и заново.
//! Кто вызывает: pools/universe_live.rs (задача сеанса).
//! От чего зависит: node/source.rs (Link), pools/{universe_tail, universe_store, listen}.rs, settings_wait.rs.
//! Настройки: venue.ws_reconnect_pause_ms, bsc.pool_events_source [bsc_dex]; dex.factory, dex.pool_manager [DEX].

use std::time::Duration;

use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256};
use serde_json::json;
use tokio::sync::mpsc;

use crate::storage::journal::Level;

use super::super::node::source::Link;
use super::listen::Pools;
use super::universe_store::{self as store, UniPool};
use super::universe_tail::{self, Source};

/// Работает до отмены (см. шапку). Принимает: Pools вселенной, канал найденного. Ошибок нет: причины — в журнал.
pub async fn run(p: Pools, found: mpsc::Sender<Vec<UniPool>>) {
    let mut changes = p.ctx.watch(vec!["dex.".into(), "bsc.pool_events_source".into()]);
    loop {
        let srcs = universe_tail::sources(&p.ctx);
        if srcs.is_empty() {
            if changes.next_batch().await.is_none() {
                return;
            }
            continue;
        }
        let why = tokio::select! {
            why = session(&p, &srcs, &found) => why,
            c = changes.next_batch() => match c {
                None => return,
                Some(_) => continue,
            },
        };
        let msg = format!("вселенная DEX ↔ DEX, новые пулы: {why}");
        p.ctx.log(Level::Warn, super::universe::KIND, msg, None).await;
        let read = || p.ctx.int("venue.ws_reconnect_pause_ms");
        let Some(ms) = super::super::settings_wait::until_ok(&p.ctx, "Новые пулы вселенной", "venue.ws", read).await
        else {
            return;
        };
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

/// Одна подписка до обрыва. Возвращает: причину конца. Ошибок нет.
async fn session(p: &Pools, srcs: &[Source], found: &mpsc::Sender<Vec<UniPool>>) -> String {
    let conn = match Link::open(&p.ctx, &p.feed, &p.heads, &p.out, "universe-created").await {
        Ok(c) => c,
        Err(e) => return e.message,
    };
    let mut addrs: Vec<Address> = srcs.iter().map(|s| s.address).collect();
    addrs.sort();
    addrs.dedup();
    let mut topics: Vec<B256> = srcs.iter().map(|s| s.topic).collect();
    topics.sort();
    topics.dedup();
    let mut sub = match conn.subscribe(json!(["logs", { "address": addrs, "topics": [topics] }])).await {
        Ok(s) => s,
        Err(e) => return e.message,
    };
    while let Some(raw) = sub.rx.recv_own().await {
        let Ok(log) = serde_json::from_str::<Log>(raw.get()) else {
            continue;
        };
        // Реорг (removed) — пул события не берётся (повтор события в новой ветке придёт заново).
        if log.removed {
            continue;
        }
        // Этап 2в: и особые виды (universe_special.rs) — хабы: якорь вселенной и обёртка натива.
        let hubs: Vec<Address> = p.tokens.usdt(&p.ctx).ok().into_iter().chain(p.ctx.addr("dex.native_wrapped").ok()).collect();
        let pools = universe_tail::resolve(&p.ctx, &hubs, srcs, std::slice::from_ref(&log)).await;
        if pools.is_empty() {
            continue;
        }
        if let Err(e) = store::save_pools(&p.ctx, &pools).await {
            p.ctx.log(Level::Warn, super::universe::KIND, e.message, None).await;
        }
        if found.send(pools).await.is_err() {
            return "служба вселенной остановлена".into();
        }
    }
    conn.end_reason().unwrap_or_else(|| "подписка закрыта".into())
}
