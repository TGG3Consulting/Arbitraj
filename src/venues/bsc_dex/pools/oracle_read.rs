//! Файл: venues/bsc_dex/pools/oracle_read.rs
//! Что делает: решение 585 ч. 4 (критика 6e663c336) — чтение оракульного AMM (Nabla, BrownFi) за ДВА обращения к узлу:
//! 1. round — одна пачка JSON-RPC на блоке: заголовок (время блока), меняющиеся факты вида (свежесть, пауза, адреса) и
//!    лесенка покупки — ответы quote модуля (quote/oracle_module.rs);
//! 2. finish — одна пачка: лесенка продажи (её суммы — выходы покупки, поэтому отдельным обращением).
//!
//! Постоянное (код Portal / фабрики и модуля, регистрация пары, ленты, слоты баланса) вид держит в памяти до смены
//! настроек (nabla.rs, brownfi_ladder.rs fixed) — читает фон при первом чтении пула; те же адреса сверяет каждая пачка.
//! • gate — перед отправкой сделки: код модуля и пара заново на последнем блоке (exec/solidly_gate.rs).
//!
//! Кто вызывает: pools/{nabla, brownfi_ladder, oracle_fresh}.rs, exec/solidly_gate.rs.
//! От чего зависит: node/rpc.rs, quote/oracle_module.rs, ladder_counter.rs, load_metric.rs, direct_module.rs.
//! Настройки: через вызываемые — dex.router, dex.module_runtime_hashes, dex.pmm_ladder_usd [DEX].

use alloy_primitives::{Address, Bytes, U64, U256};
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::super::quote::oracle_module;
use super::super::tokens::Tokens;
use super::families::Family;
use super::nami_batch::Request;
use super::registry::{Entry, Registry};
use super::{ladder_counter, load_metric};
use crate::core::types::{LadderPoint, OracleStale, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

type Row = GatewayResult<Box<RawValue>>;

/// Что читаем: вид, адрес пула (Nabla — роутер, BrownFi — пара), токены по возрастанию, встречный токен, тег блока.
pub(super) struct Market<'a> {
    pub f: &'a Family,
    pub pool: Address,
    pub tokens: (Address, Address),
    pub counter: Address,
    pub tag: String,
}

/// Ответ первой пачки: время блока, факты в порядке запросов, точки покупки.
pub(super) struct Round {
    pub time: u64,
    pub facts: Vec<Bytes>,
    pub bought: Vec<LadderPoint>,
}

/// Суммы лесенки: покупки (во встречном токене) и продажи (в монете). Считаются по памяти.
pub(super) struct Sizes {
    pub buys: Vec<U256>,
    pub sells: Vec<U256>,
}

impl Market<'_> {
    /// Монета пары — не встречный токен. Ошибок нет.
    fn coin(&self) -> Address {
        if self.counter == self.tokens.0 { self.tokens.1 } else { self.tokens.0 }
    }

    /// Суммы лесенки обеих сторон. Ошибки: неверная dex.pmm_ladder_usd, decimals с узла.
    pub async fn sizes(&self, ctx: &Ctx, tokens: &Tokens, reg: &Registry) -> GatewayResult<Sizes> {
        let (buys, sells) = tokio::try_join!(
            ladder_counter::amounts(ctx, tokens, reg, self.f.id, self.counter),
            ladder_counter::amounts(ctx, tokens, reg, self.f.id, self.coin())
        )?;
        Ok(Sizes { buys, sells })
    }

    /// Запросы quote модуля на суммы входа. Ошибки: настройки модуля, слот баланса (BrownFi).
    fn asks(&self, ctx: &Ctx, path: (Address, Address), sizes: &[U256]) -> GatewayResult<Vec<Request>> {
        let module = ctx.dex_addr("dex.router", self.f.id)?;
        sizes
            .iter()
            .map(|&amount| {
                let input = oracle_module::ask(ctx, self.f, self.pool, path, amount)?;
                let tx = json!({"to": module, "input": input});
                Ok(("eth_call", oracle_module::params(ctx, self.f, self.tokens, tx, &self.tag)?))
            })
            .collect()
    }

    /// Первая пачка (см. шапку). Принимает: окружение, запросы фактов, суммы покупки. Ошибки: узел, откат факта.
    pub async fn round(&self, ctx: &Ctx, facts: Vec<Request>, buys: &[U256]) -> GatewayResult<Round> {
        #[derive(Deserialize)]
        struct Header {
            timestamp: U64,
        }
        let n = facts.len();
        let mut calls: Vec<Request> = vec![("eth_getBlockByNumber", json!([self.tag, false]))];
        calls.extend(facts);
        calls.extend(self.asks(ctx, (self.counter, self.coin()), buys)?);
        let mut rows = rpc::batch(ctx, &calls).await?.into_iter();
        let bad = |why: String| ctx.err(ErrorCode::BadResponse, why);
        let head = rows.next().ok_or_else(|| bad("пустая пачка".into()))??;
        let head: Header = serde_json::from_str(head.get()).map_err(|e| bad(format!("заголовок блока: {e}")))?;
        let facts = rows
            .by_ref()
            .take(n)
            .map(|r| serde_json::from_str(r?.get()).map_err(|e| bad(e.to_string())))
            .collect::<GatewayResult<Vec<Bytes>>>()?;
        Ok(Round { time: head.timestamp.to(), facts, bought: points(ctx, buys, rows)? })
    }

    /// Состояние пула: устаревшая цена — без лесенки; иначе вторая пачка (продажа) и лесенки обеих сторон. Принимает:
    /// окружение, итог свежести, точки покупки, суммы продажи, поколение настроек до чтения. Ошибки: узел, StaleData.
    pub async fn finish(&self, ctx: &Ctx, stale: Option<OracleStale>, bought: Vec<LadderPoint>, mut sells: Vec<U256>, generation: u64) -> GatewayResult<PoolState> {
        let (pair, coin) = (self.tokens, self.coin());
        if stale.is_some() {
            let mut state = load_metric::state(pair, coin, pair.0, None, Vec::new(), Vec::new());
            if let PoolState::OraclePmm(d) = &mut state {
                d.stale = stale;
            }
            return Ok(state);
        }
        sells.extend(bought.iter().map(|p| p.amount_out));
        sells.sort_unstable();
        sells.dedup();
        let calls = self.asks(ctx, (coin, self.counter), &sells)?;
        let sold = points(ctx, &sells, rpc::batch(ctx, &calls).await?.into_iter())?;
        super::super::settings_epoch::check(ctx, generation)?;
        let feasible = (!bought.is_empty() || !sold.is_empty()).then_some(0);
        Ok(load_metric::state(pair, coin, pair.0, feasible, bought, sold))
    }
}

/// Точки лесенки из ответов quote: откат или 0 — точки нет. Ошибки: узел, ответ не байты.
fn points(ctx: &Ctx, sizes: &[U256], rows: impl Iterator<Item = Row>) -> GatewayResult<Vec<LadderPoint>> {
    let mut out = Vec::new();
    for (&amount_in, row) in sizes.iter().zip(rows) {
        let raw = match row {
            Ok(x) => x,
            Err(e) if e.code == ErrorCode::SwapReverted => continue,
            Err(e) => return Err(e),
        };
        let raw: Bytes = serde_json::from_str(raw.get()).map_err(|e| ctx.err(ErrorCode::BadResponse, e.to_string()))?;
        if let Some(amount_out) = oracle_module::payout(&raw) {
            out.push(LadderPoint { amount_in, amount_out });
        }
    }
    Ok(out)
}

/// Что делает: перед отправкой — код модуля (dex.module_runtime_hashes) и пара по реестру на блоке `at` заново.
/// Принимает: окружение, пул, селектор блока (хеш). Ошибки: InvalidAddress — код не тот; NotApplicable — пара или
/// оракул изменились; узел.
pub(in crate::venues::bsc_dex) async fn gate(ctx: &Ctx, e: &Entry, at: &Value) -> GatewayResult<()> {
    let (f, pool, tokens) = (e.family, e.pool.reference.address(), (e.pool.token0, e.pool.token1));
    let module = ctx.dex_addr("dex.router", f.id)?;
    if f.variant.book_levels() {
        // Книга (585 ч. 4): рынок и роли перечитывает загрузчик вида на том же блоке.
        let book = super::book_events::load(ctx, f, pool, tokens, at);
        return tokio::try_join!(super::direct_module::verify_code(ctx, f.id, module, at), book).map(|_| ());
    }
    let market = async {
        if f.variant.brownfi() {
            super::brownfi::market(ctx, f, pool, tokens, at).await
        } else {
            super::nabla::market(ctx, f, pool, tokens, at).await
        }
    };
    tokio::try_join!(super::direct_module::verify_code(ctx, f.id, module, at), market).map(|_| ())
}
