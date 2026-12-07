//! Файл: venues/bsc_dex/pools/per_block_integral.rs
//! Что делает: лёгкое чтение каждым блоком пулов Algebra Integral, чьё состояние ведут события (виды, которые не
//! перечитываются каждым блоком целиком — per_block.rs needs: основной algebra_integral — THENA V3 на BSC, Hydrex на
//! Base): ТОЛЬКО комиссия следующего обмена — globalState и fee() всех таких пулов реестра площадки одним обращением к
//! узлу (node/call.rs try_many) на новом блоке; комиссия — по тому же правилу, что у полного чтения и «только комиссии»
//! (integral_fee.rs dynamic: флаг DYNAMIC_FEE в pluginConfig — fee() пула, иначе lastFee). Цена, ликвидность, тики — по
//! событиям, как раньше.
//!
//! Зачем (факт живого бота base_dex 29.11.2026): у hydrex-integral VVV 0xb651…5f17 память после последнего события
//! (блок 63794604) через 1369 блоков без событий пула совпала с узлом во всём, кроме комиссии: память 2919, узел 2918
//! (dex.quoter_memory, «память неверна» → полное перечитывание, решение 382). При DYNAMIC_FEE fee() пула — это
//! getCurrentFee() плагина (AlgebraPoolBase.sol#L145-L150, integral-core 1.2.10 1ff43e1), а у AlgebraBasePluginV1 она
//! интерполирует среднюю волатильность по времени без новой точки оракула (docs/DECISIONS.md, QuickSwap V4 Base:
//! «view fee() = getCurrentFee() … после паузы расходится») — комиссия меняется со временем без события пула. Виды
//! Integral, которые и так читаются каждым блоком целиком (Nami, Supernova, QuickSwap, BasePluginV1/Treble, Cypher,
//! Theorem), сюда не входят. Для всех сетей.
//!
//! Одна задача площадки, а не ветка «новый блок» сессий пачек (задача settle-bsc-regress, 29.11.2026). Раньше
//! (a8a7fabf6) чтение шло внутри сессии пачки (per_block.rs others): каждая пачка с таким пулом включала ветку «новый
//! блок» на КАЖДОМ блоке, ждала полосы событий всех таких пулов (session_lanes.rs settle_block) и ответа узла классом
//! Background — всё это время события остальных пулов пачки ждали (живой бот BSC 29.11.2026, сборка e8fe375c5:
//! dex.quoter_memory «событие пула … есть у узла, память его не применила» — thena-v3 ETH: память 136440831, событие
//! 136440976, голова 136441045; pancakeswap-v3-bsc SHIB, pancakeswap-infinity-clmm USD1 — то же на 190–200 блоков).
//! Теперь сессии пачек это чтение не делают и не ждут: одна задача (run) на голове читает комиссию всех таких пулов
//! реестра одной пачкой вызовов; пока чтение идёт, новые головы не копятся (watch — последняя), следующее чтение — на
//! самой свежей голове. Ядро получает пул только при реальной смене комиссии (как раньше).
//! Порядок с событиями (одна запись — согласованное состояние): комиссия, прочитанная на блоке B, записывается, только
//! если память пула не новее B (synced_block ≤ B) — полное перечитывание по событию на более позднем блоке её не
//! затирает; перечитывание на более раннем блоке, пришедшее после записи, даёт состояние того блока целиком (комиссия
//! того же блока), а следующая голова снова читает комиссию. Позиция памяти (synced_block / synced_log) не трогается —
//! её ведут события. Пул «в обновлении» (решение 357, settle.rs pending) и на паузе после неудач (pool_fail.rs) не
//! читается. Не прочитался — недостоверен и отметка неудачи (как pool_fail.rs block_failed у чтений каждым блоком).
//! Кто вызывает: pools/market.rs (задача площадки).
//! От чего зависит: integral_fee.rs (dynamic), abi_algebra_integral.rs, node/call.rs, node/heads.rs, registry.rs
//! (integral_light), emit_pool.rs (через listen_log::emit), pool_fail.rs, per_block.rs (integral_light), listen.rs.
//! Настройки: dex.multicall3 [площадка] (через try_many).
//!
//! globalState() / fee() — IAlgebraPoolState.sol#L44, #L117 (cryptoalgebra/Algebra 1ff43e11407872f7c09b001cdeee1a59d2c334ec).

use alloy::sol_types::SolCall;
use alloy_primitives::Bytes;

use crate::core::types::{PoolRef, PoolState};
use crate::gateway::errors::ErrorCode;

use super::super::node::call;
use super::abi_algebra_integral::IAlgebraIntegralPool as P;
use super::listen::{End, Pools};
use super::registry::Entry;
use super::{integral_fee, listen_log, per_block, pool_fail};

/// Комиссия пула из ответов globalState и fee() (правило integral_fee.rs). Ошибки (текст): откат или ответ не по ABI.
fn fee_of(gs: &Result<Bytes, String>, fee: &Result<Bytes, String>) -> Result<u32, String> {
    let gs = gs.as_ref().map_err(|e| format!("globalState: {e}"))?;
    let gs = call::decode::<P::globalStateCall>(gs).map_err(|e| e.message)?;
    if !integral_fee::dynamic(gs.pluginConfig) {
        return Ok(u32::from(gs.lastFee));
    }
    let raw = fee.as_ref().map_err(|e| format!("fee(): {e}"))?;
    Ok(u32::from(
        call::decode::<P::feeCall>(raw).map_err(|e| e.message)?,
    ))
}

/// Задача площадки (см. шапку): на каждой новой голове — комиссия всех таких пулов реестра. Работает, пока жив поток
/// голов и канал ядра. Ошибок не возвращает.
pub async fn run(p: Pools) {
    let mut heads = p.heads.watch();
    while heads.changed().await.is_ok() {
        let Some(block) = heads.borrow_and_update().as_ref().map(|h| h.number) else {
            continue;
        };
        if on_head(&p, block).await.is_err() {
            return;
        }
    }
}

/// Пулы реестра на блоке: одна пачка globalState + fee() на все. Принимает: окружение, номер блока.
/// Ошибки: End — ядро закрыло канал.
pub async fn on_head(p: &Pools, block: u64) -> Result<(), End> {
    // Под чтением реестра — только вид и ссылка (без чужих замков); отметки «в обновлении» и паузы — после.
    let items: Vec<std::sync::Arc<Entry>> = p
        .reg
        .matching(|e| {
            per_block::integral_light(e.family) && matches!(e.pool.reference, PoolRef::Contract(_))
        })
        .into_iter()
        .filter(|e| !p.holds.pending(&e.pool.reference) && !pool_fail::paused(p, &e.pool.reference))
        .collect();
    if items.is_empty() {
        return Ok(());
    }
    let mut calls = Vec::with_capacity(items.len() * 2);
    for e in &items {
        let a = e.pool.reference.address();
        calls.push((a, Bytes::from(P::globalStateCall {}.abi_encode())));
        calls.push((a, Bytes::from(P::feeCall {}.abi_encode())));
    }
    let rows = match call::try_many(&p.ctx, &calls, &call::block_tag(block)).await {
        Ok(rows) => rows,
        Err(e) => {
            for x in &items {
                failed(p, x, &e).await;
            }
            return Ok(());
        }
    };
    for (n, x) in items.iter().enumerate() {
        let got = match (rows.get(2 * n), rows.get(2 * n + 1)) {
            (Some(gs), Some(fee)) => fee_of(gs, fee),
            _ => Err("ответов меньше, чем вызовов".to_string()),
        };
        match got {
            Ok(fee) => put(p, &x.pool.reference, fee, block)?,
            Err(why) => {
                let e = p.ctx.err(
                    ErrorCode::BadResponse,
                    format!("Algebra Integral: комиссия на блоке {block}: {why}"),
                );
                failed(p, x, &e).await;
            }
        }
    }
    Ok(())
}

/// Не прочитался: недостоверен и отметка неудачи с причиной (как pool_fail.rs block_failed). Ошибок нет.
async fn failed<R: pool_fail::Reason + ?Sized>(p: &Pools, e: &Entry, why: &R) {
    p.reg.update(&e.pool.reference, |x| x.valid = false);
    pool_fail::note(p, &e.pool.reference, e.family.title, &e.ticker, why).await;
}

/// Комиссия блока `block` в состояние Algebra, если память пула не новее этого блока (см. шапку); сменилась и запись
/// достоверна — пул ядру. Ошибки: End — ядро закрыло канал.
fn put(p: &Pools, r: &PoolRef, fee: u32, block: u64) -> Result<(), End> {
    let changed = p.reg.update(r, |e| {
        if e.synced_block > block {
            return None;
        }
        let PoolState::Algebra { fee: now, .. } = &mut e.pool.state else {
            return None;
        };
        if *now == fee {
            return None;
        }
        *now = fee;
        e.valid.then(|| e.pool.clone())
    });
    match changed.flatten() {
        Some(pool) => listen_log::emit(p, pool),
        None => Ok(()),
    }
}
