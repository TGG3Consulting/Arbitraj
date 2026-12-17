//! Файл: venues/bsc_dex/pools/universe_aqua.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — пулы Aqua (aqua_swapvm, 1inch Aqua + SwapVM) во
//! вселенной. Пул Aqua — не контракт, а программа мейкера: запись реестра (dex.factory) Shipped(maker, app,
//! strategyHash, strategy) и валюты программы из Pushed(…, token, …) (1inch Aqua — events-and-interfaces, ссылка в
//! aqua.rs). Рынок ведёт их книгой aqua_book.rs (история — aqua_history.rs, только со встречным токеном подписки).
//! Вселенная за один проход волн:
//! 1. роли реестра и движка — Roles::checked (как у рынка: адреса и хеши кода из настроек DEX);
//! 2. история событий Shipped и Pushed реестра с блока развёртывания (deploy_block.rs AQUA) до головы кусками
//!    dex.logs_block_batch; разбор — Book::observe (тот же, что у рынка; Swapped движка не читается — валюты программы
//!    дают Pushed, а обменов в истории в сотни раз больше: запись first_run_dex_2026-11-26 aqua_ethereum_directory);
//! 3. открытые программы — aqua_attach::live (тот же rawBalances, что у рынка: валюта открыта при count 1..255, у
//!    программы ≥ 2 открытых валют) → книга процесса (aqua_book::publish — как делает рынок для своих пар): по ней
//!    проверка пула (aqua_directory::identity) находит программу;
//! 4. пулы вселенной — каждая пара открытых валют программы, оба направления платежа (`first`): id ребра —
//!    aqua::edge (тот же, что у кандидатов рынка aqua_directory::scan), ссылка — синглтон (движок, id); без предотбора
//!    (у программы нет своего адреса с балансами — universe_state.rs Direct).
//!
//! Книга процесса — в памяти: после перезапуска её заполняет этот же проход (служба начинает с прохода волн).
//! Кто вызывает: pools/universe_more.rs.
//! От чего зависит: ctx.rs, node/rpc.rs, quote/white_state.rs, pools/{aqua, aqua_book, aqua_attach, deploy_block, scan,
//! families, universe_store}.rs.
//! Настройки: dex.factory, dex.quoter, dex.factory_runtime_hash, dex.quoter_runtime_hash [DEX aqua_swapvm];
//! dex.logs_block_batch [bsc_dex].

use std::collections::BTreeSet;

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, B256};
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::super::quote::white_state;
use super::aqua::{self, IAqua, Roles};
use super::aqua_book::{self, Book};
use super::families::Family;
use super::universe_store::{SRC_ENUM, UniPool};

/// Пулы вселенной открытых программ `book` (чистая функция): каждая пара валют, оба `first`. Принимает: id DEX, движок,
/// книгу, блок. Ошибок нет.
pub(super) fn rows(family: &str, engine: Address, book: &Book, block: u64) -> Vec<UniPool> {
    let mut out = Vec::new();
    for h in book.hashes() {
        let assets: Vec<Address> = book.assets(h).map(|a| a.iter().copied().collect()).unwrap_or_default();
        out.extend(pairs(family, engine, h, &assets, block));
    }
    out
}

/// Пулы одной программы `h` с валютами `assets` (чистая функция): каждая пара (меньший, больший адрес), оба `first`.
/// Ошибок нет.
pub fn pairs(family: &str, engine: Address, h: B256, assets: &[Address], block: u64) -> Vec<UniPool> {
    let mut t: Vec<Address> = assets.iter().copied().filter(|a| !a.is_zero()).collect();
    t.sort();
    t.dedup();
    let mut out = Vec::new();
    for (i, a) in t.iter().enumerate() {
        for b in &t[i + 1..] {
            for first in [false, true] {
                out.push(UniPool {
                    family: family.to_string(),
                    address: engine,
                    token0: *a,
                    token1: *b,
                    source: SRC_ENUM.into(),
                    block,
                    live: true,
                    id: Some(aqua::edge(h, (*a, *b), first)),
                    multi: false,
                    cand: None,
                });
            }
        }
    }
    out
}

/// Проход по виду `f` (см. шапку). Возвращает: пулы открытых программ. Ошибки: настройки DEX, узел, роли не
/// подтверждены (aqua::bad).
pub async fn find(ctx: &Ctx, f: &'static Family) -> GatewayResult<Vec<UniPool>> {
    let chain = ctx.chain_id().ok_or_else(|| aqua::bad(ctx))?;
    let tip = white_state::head(ctx, "latest").await?;
    let roles = Roles::checked(ctx, f, &tip.selector()).await?;
    let start = super::deploy_block::get(ctx, f, roles.registry, super::deploy_block::AQUA).await?;
    let batch = super::scan::batch_size(ctx)?;
    let end_at = tip.number.to::<u64>();
    let topics = [IAqua::Shipped::SIGNATURE_HASH, IAqua::Pushed::SIGNATURE_HASH];
    let mut book = Book::default();
    let mut s = start;
    while s <= end_at {
        let e = end_at.min(s.saturating_add(batch - 1));
        let filter = json!({"address": [roles.registry], "topics": [topics],
            "fromBlock": format!("{s:#x}"), "toBlock": format!("{e:#x}")});
        let mut logs: Vec<Log> = rpc::call(ctx, "eth_getLogs", json!([filter])).await?;
        logs.sort_by_key(|l| (l.block_number, l.log_index));
        for log in &logs {
            let _ = book.observe(roles, log);
        }
        s = e + 1;
    }
    let jobs: BTreeSet<(B256, Address)> = book
        .hashes()
        .flat_map(|h| book.assets(h).into_iter().flatten().map(move |t| (h, *t)))
        .collect();
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    let active = super::aqua_attach::live(ctx, roles, &book, jobs, &tip.selector()).await?;
    aqua_book::publish(chain, roles, active.clone());
    Ok(rows(f.id, roles.engine, &active, end_at))
}
