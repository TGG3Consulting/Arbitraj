//! Файл: venues/bsc_dex/pools/per_block_integral.rs
//! Что делает: лёгкое чтение каждым блоком пулов Algebra Integral, чьё состояние ведут события (виды, которые не
//! перечитываются каждым блоком целиком — per_block.rs needs: основной algebra_integral, Hydrex): ТОЛЬКО комиссия
//! следующего обмена — globalState и fee() всех таких пулов пачки одним обращением к узлу (node/call.rs try_many) на
//! новом блоке; комиссия — по тому же правилу, что у полного чтения и «только комиссии» (integral_fee.rs dynamic: флаг
//! DYNAMIC_FEE в pluginConfig — fee() пула, иначе lastFee). Цена, ликвидность, тики — по событиям, как раньше.
//!
//! Зачем (факт живого бота base_dex 29.11.2026): у hydrex-integral VVV 0xb651…5f17 память после последнего события
//! (блок 63794604) через 1369 блоков без событий пула совпала с узлом во всём, кроме комиссии: память 2919, узел 2918
//! (dex.quoter_memory, «память неверна» → полное перечитывание, решение 382). При DYNAMIC_FEE fee() пула — это
//! getCurrentFee() плагина (AlgebraPoolBase.sol#L145-L150, integral-core 1.2.10 1ff43e1), а у AlgebraBasePluginV1 она
//! интерполирует среднюю волатильность по времени без новой точки оракула (docs/DECISIONS.md, QuickSwap V4 Base:
//! «view fee() = getCurrentFee() … после паузы расходится») — комиссия меняется со временем без события пула. Виды
//! Integral, которые и так читаются каждым блоком целиком (Nami, Supernova, QuickSwap, BasePluginV1/Treble, Cypher,
//! Theorem), сюда не входят. Для всех сетей (BSC — тот же основной вид algebra_integral).
//! Запись: только комиссия в состоянии Algebra (Registry::update — новое поколение, только если комиссия сменилась),
//! позиция памяти (synced_block / synced_log) не трогается — её ведут события; сменилась и запись достоверна — пул
//! ядру. Пул «в обновлении» (решение 357, settle.rs pending) не трогается. Не прочитался — pool_fail.rs block_failed
//! (как у лёгкого чтения Aero, per_block_aero.rs).
//! Кто вызывает: pools/per_block.rs (others).
//! От чего зависит: integral_fee.rs (dynamic), abi_algebra_integral.rs, node/call.rs, registry.rs, emit_pool.rs (через
//! listen_log::emit), pool_fail.rs, discover.rs (Found), listen.rs (Pools).
//! Настройки: dex.multicall3 [площадка] (через try_many).
//!
//! globalState() / fee() — IAlgebraPoolState.sol#L44, #L117 (cryptoalgebra/Algebra 1ff43e11407872f7c09b001cdeee1a59d2c334ec).

use alloy::sol_types::SolCall;
use alloy_primitives::Bytes;

use crate::core::types::{PoolRef, PoolState};
use crate::gateway::errors::ErrorCode;

use super::super::node::call;
use super::abi_algebra_integral::IAlgebraIntegralPool as P;
use super::discover::Found;
use super::listen::{End, Pools};
use super::{integral_fee, listen_log, pool_fail};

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

/// Пулы вида на блоке: одна пачка globalState + fee() на все. Принимает: окружение пачки, пулы, номер блока.
/// Ошибки: End — ядро закрыло канал.
pub async fn on_head(p: &Pools, pools: &[&(Found, String)], block: u64) -> Result<(), End> {
    let items: Vec<&Found> = pools
        .iter()
        .map(|(f, _)| f)
        .filter(|f| matches!(f.reference, PoolRef::Contract(_)))
        .filter(|f| !p.holds.pending(&f.reference) && p.reg.get(&f.reference).is_some())
        .collect();
    if items.is_empty() {
        return Ok(());
    }
    let mut calls = Vec::with_capacity(items.len() * 2);
    for f in &items {
        let a = f.reference.address();
        calls.push((a, Bytes::from(P::globalStateCall {}.abi_encode())));
        calls.push((a, Bytes::from(P::feeCall {}.abi_encode())));
    }
    let rows = match call::try_many(&p.ctx, &calls, &call::block_tag(block)).await {
        Ok(rows) => rows,
        Err(e) => {
            for f in &items {
                pool_fail::block_failed(p, f, &e).await;
            }
            return Ok(());
        }
    };
    for (n, f) in items.iter().enumerate() {
        let got = match (rows.get(2 * n), rows.get(2 * n + 1)) {
            (Some(gs), Some(fee)) => fee_of(gs, fee),
            _ => Err("ответов меньше, чем вызовов".to_string()),
        };
        match got {
            Ok(fee) => put(p, f, fee)?,
            Err(why) => {
                let e = p.ctx.err(
                    ErrorCode::BadResponse,
                    format!("Algebra Integral: комиссия на блоке {block}: {why}"),
                );
                pool_fail::block_failed(p, f, &e).await;
            }
        }
    }
    Ok(())
}

/// Комиссия в состояние Algebra; сменилась и запись достоверна — пул ядру. Ошибки: End — ядро закрыло канал.
fn put(p: &Pools, f: &Found, fee: u32) -> Result<(), End> {
    let changed = p.reg.update(&f.reference, |e| {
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
