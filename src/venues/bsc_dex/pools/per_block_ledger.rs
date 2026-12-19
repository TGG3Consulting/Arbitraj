//! Файл: venues/bsc_dex/pools/per_block_ledger.rs
//! Что делает: решение 580 — на новом блоке перечитать пары RouterLedger ОДНОЙ пачкой на держателя (Н6): касса держателя
//! меняется обменами в любой его паре и публичными reBalance/take без событий этой пары, поэтому каждая пара класса
//! перечитывается каждой головой без условия «мелкий» (Н8). В пачке: код держателя (сверка с dex.router_runtime_hash),
//! getReserves + getTokenInPair×2 каждой пары (учёт = резервы), balanceOf(держатель) по множеству токенов его пар — у
//! всех пар держателя один cash одного блока (I5). pair.router() задаётся один раз в initialize пары (UniswapV2Pair
//! L532-L537) — читается при подключении (ledger_state.rs), адаптер — при подключении и перед отправкой (fresh).
//! Запись в реестр и отправка ядру — как reload::load_one (put_emit). Не прочитался — pool_fail block_failed (пул
//! недостоверен, причина в журнал).
//! Кто вызывает: pools/per_block.rs (others, рядом с Balancer V2).
//! От чего зависит: pools/ledger_state.rs (запросы, сверки), reload.rs (put_emit, skip_same, load_one_block),
//! load.rs (renewed, Loaded), pool_fail.rs, node/call.rs (block_tag).
//! Настройки: dex.router_runtime_hash [DEX вида v2_router_ledger*].

use std::collections::HashMap;

use alloy_primitives::{Address, U256, keccak256};
use serde_json::json;

use crate::core::types::{PoolState, pool_ledger::LedgerState};
use crate::gateway::errors::GatewayResult;

use super::super::node::call;
use super::discover::Found;
use super::ledger_state::{self as ls, ILedger};
use super::listen::{End, Pools};
use super::load::{self, Loaded};
use super::registry::Entry;
use super::{pool_fail, reload};

/// Пары одного держателя одной DEX: (держатель, id DEX) → записи.
type Groups<'a> = Vec<((Address, &'static str), Vec<(&'a Found, Entry)>)>;

/// Все пары класса на блоке. Принимает: пары (с тикерами), номер блока. Ошибки: End — ядро закрыло канал.
pub async fn on_head(p: &Pools, pools: &[&(Found, String)], block: u64) -> Result<(), End> {
    let mut groups: Groups = Vec::new();
    for (f, t) in pools.iter().copied() {
        let Some(e) = p.reg.get(&f.reference) else { continue };
        let PoolState::Ledger(s) = &e.pool.state else {
            // Пул ещё не прочитан как Ledger (смена вида на лету) — обычным путём, с проверкой признака.
            if let Err(why) = reload::load_one_block(p, f, t, block).await? {
                pool_fail::block_failed(p, f, &why).await;
            }
            continue;
        };
        let key = (s.holder, f.family.id);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push((f, e)),
            None => groups.push((key, vec![(f, e)])),
        }
    }
    let skip = reload::skip_same(p);
    for ((holder, _), list) in groups {
        match group(p, holder, &list, block).await {
            Ok(states) => {
                // Ошибка одной пары (учёт ≠ резервам) не рвёт пачку держателя: недостоверна только эта пара.
                for ((f, e), st) in list.iter().zip(states) {
                    match st {
                        Ok(st) => {
                            let loaded = Loaded { state: PoolState::Ledger(Box::new(st)), ticks: None, bins: None, fee_pips: None };
                            reload::put_emit(p, load::renewed(e, block, loaded), skip).await?;
                        }
                        Err(why) => pool_fail::block_failed(p, f, &why).await,
                    }
                }
            }
            Err(why) => {
                for (f, _) in &list {
                    pool_fail::block_failed(p, f, &why).await;
                }
            }
        }
    }
    Ok(())
}

/// Одна пачка держателя. Принимает: окружение пулов, держателя, его пары, блок. Возвращает: снимок или ошибку каждой
/// пары по порядку (учёт ≠ резервам, ABI). Ошибки группы: код держателя, настройки, узел, касса не по ABI.
async fn group(p: &Pools, holder: Address, list: &[(&Found, Entry)], block: u64) -> GatewayResult<Vec<GatewayResult<LedgerState>>> {
    let ctx = &p.ctx;
    let f = list[0].1.family;
    let tag = json!(call::block_tag(block));
    let expected = ls::holder_hash(ctx, f)?;
    let mut tokens: Vec<Address> = Vec::new();
    let mut req = vec![("eth_getCode", json!([holder, tag]))];
    for (_, e) in list {
        let pool = e.pool.reference.address();
        req.push(ls::view(&tag, pool, ILedger::getReservesCall {}));
        for t in [e.pool.token0, e.pool.token1] {
            req.push(ls::view(&tag, holder, ILedger::getTokenInPairCall { pair: pool, token: t }));
            if !tokens.contains(&t) {
                tokens.push(t);
            }
        }
    }
    let base = req.len();
    req.extend(tokens.iter().map(|t| ls::view(&tag, *t, ILedger::balanceOfCall { account: holder })));
    let got = ls::read(ctx, &req).await?;
    if got[0].is_empty() || keccak256(&got[0]) != expected {
        return Err(ls::wrong(ctx, f, "код держателя pair.router() не совпал с dex.router_runtime_hash"));
    }
    let mut cash: HashMap<Address, U256> = HashMap::new();
    for (i, t) in tokens.iter().enumerate() {
        cash.insert(*t, call::decode::<ILedger::balanceOfCall>(&got[base + i])?);
    }
    let mut out = Vec::with_capacity(list.len());
    for (n, (_, e)) in list.iter().enumerate() {
        let at = 1 + n * 3;
        let c = [cash[&e.pool.token0], cash[&e.pool.token1]];
        out.push(ls::ledger(ctx, e.family, &got[at], &got[at + 1], &got[at + 2]).map(|r| LedgerState::read(r, c, block, holder)));
    }
    Ok(out)
}
