//! Файл: venues/bsc_dex/pools/asleep_read.rs
//! Что делает: решение 694 — лёгкое чтение спящих пулов рынка для круга перепроверки: сменилось ли состояние пула с тех пор,
//! как бот его помнит. В реестр не пишет ничего: старый ответ круга не может затереть свежую запись.
//! - V2, V3, V4 и Infinity CL — голова пула (резервы; цена, тик, ликвидность), DODO — четыре ответа кривой: все пулы порции
//!   вместе, частями по dex.load_batch. Карта тиков не читается: она меняется добавлением ликвидности, а его слышно и во сне;
//! - остальные виды — своим загрузчиком (load_batch_par.rs), как при полном чтении; оракул THENA Fusion при этом не попадает в
//!   книгу (fusion_book.rs isolated);
//! - не сравнивается то, что зависит от момента чтения, а не от пула: комиссия Algebra и пулов менеджера (V4, Infinity), время блока
//!   у Liquidity Book, у Ekubo — всё, что пропускает и сверка памяти (exec/quoter_refetch_ekubo.rs). Иначе пул «менялся» бы каждый круг.
//!
//! Кто вызывает: pools/asleep_lap.rs. От чего зависит: pools/{load_batch, load_batch_v2v3, load_batch_par, load_dodo, load,
//! fusion_book, state_gen, registry}.rs, exec/quoter_refetch_ekubo.rs. Настройки: dex.load_batch, dex.block_read_parallel_max; через загрузчики — их.

use std::sync::Arc;

use alloy_primitives::{Address, Bytes};

use crate::core::types::{PoolRef, PoolState};

use super::super::exec::quoter_refetch_ekubo;
use super::super::node::call::block_tag;
use super::fee_fresh::Extras;
use super::listen::Pools;
use super::load_batch::{Miss, Stage, Want, batch, miss, one_by_one};
use super::load_batch_v2v3::{PoolStateTick, head, parse_head, run};
use super::registry::Entry;
use super::{fusion_book, load, load_batch_par, load_dodo, per_block, state_gen};

/// Сменилось ли состояние пулов к блоку. Принимает: окружение, записи реестра, блок. Возвращает: по каждой в том же порядке —
/// сменилось ли, или причина, по которой пул не прочитан. Ошибок нет.
pub async fn changed(p: &Pools, list: &[Arc<Entry>], block: u64) -> Vec<Result<bool, Miss>> {
    let size = match batch(&p.ctx) {
        Ok(n) => n,
        Err(e) => return list.iter().map(|_| Err(e.clone())).collect(),
    };
    let wants: Vec<Want> = list.iter().map(|e| want(e)).collect();
    let mut out: Vec<Option<Result<bool, Miss>>> = list.iter().map(|_| None).collect();
    let (mut light, mut stage): (Vec<usize>, Stage) = Default::default();
    let mut own = Vec::new();
    for (i, w) in wants.iter().enumerate() {
        match calls(p, w) {
            Some(Ok(c)) => {
                light.push(i);
                stage.push(c);
            }
            Some(Err(why)) => out[i] = Some(Err(why)),
            None => own.push(i),
        }
    }
    let answers = run(&p.ctx, &stage, &block_tag(block), size).await;
    for (i, a) in light.into_iter().zip(answers) {
        let state = a.map_err(miss).and_then(|b| parse(&wants[i], &b));
        out[i] = Some(state.map(|state| {
            let mut now = (*list[i]).clone();
            now.pool.state = state;
            differs(&list[i], now)
        }));
    }
    if !own.is_empty() {
        let wants: Vec<Want> = own.iter().map(|&i| wants[i]).collect();
        let par = load_batch_par::limit(&p.ctx, per_block::PAR);
        let read = load_batch_par::states_with(&p.ctx, &p.tokens, &p.reg, &wants, block, par);
        for (i, l) in own.into_iter().zip(fusion_book::isolated(read).await) {
            out[i] = Some(l.map(|l| differs(&list[i], load::renewed(&list[i], block, l))));
        }
    }
    out.into_iter().map(|o| o.unwrap_or_else(|| Err(miss("состояние пула не собрано (внутренняя ошибка)")))).collect()
}

/// Что читать — по записи реестра. Ошибок нет.
fn want(e: &Entry) -> Want<'_> {
    Want {
        family: e.family,
        reference: &e.pool.reference,
        spacing: e.pool.tick_spacing,
        step: e.pool.bin_step,
        usdt: e.usdt,
        token0: e.pool.token0,
        token1: e.pool.token1,
    }
}

/// Вызовы лёгкого чтения пула. None — вид читается только своим загрузчиком. Ошибки: причина (ссылка не того вида, нет адреса).
fn calls(p: &Pools, w: &Want) -> Option<Result<Vec<(Address, Bytes)>, Miss>> {
    match w.reference {
        PoolRef::Contract(a) if w.family.proto.is_dodo() => Some(Ok(load_dodo::calls(*a).to_vec())),
        PoolRef::Multi { .. } => None,
        _ if one_by_one(w.family) || w.family.variant.live_v2_fee() => None,
        _ => Some(head(&p.ctx, w, Extras::default())),
    }
}

/// Состояние по ответам calls. Ошибки: причина (ответов мало, ответ не по ABI).
fn parse(w: &Want, b: &[Bytes]) -> Result<PoolState, Miss> {
    if w.family.proto.is_dodo() {
        return load_dodo::parse(b);
    }
    parse_head(w, b).map(|h| match h {
        PoolStateTick::V2(s) | PoolStateTick::Ticked(s, _) => s,
    })
}

/// Другое ли состояние у `now`, чем помнит бот, — без того, что меняется само (см. шапку). Ошибок нет.
pub fn differs(old: &Entry, now: Entry) -> bool {
    if let (PoolState::Ekubo(a), PoolState::Ekubo(b)) = (&old.pool.state, &now.pool.state) {
        return !quoter_refetch_ekubo::same(a, b);
    }
    !state_gen::same(&timeless(old.clone()), &timeless(now))
}

/// Запись без комиссии и времени чтения — у видов, где они меняются сами. Ошибок нет.
fn timeless(mut e: Entry) -> Entry {
    match &mut e.pool.state {
        PoolState::Cl { protocol_fee, lp_fee, .. } | PoolState::Bin { protocol_fee, lp_fee, .. } => {
            (*protocol_fee, *lp_fee) = (0, 0);
        }
        PoolState::Algebra { fee, fee_otz, .. } => (*fee, *fee_otz) = (0, None),
        PoolState::LbBin(d) => d.block_ts = 0,
        _ => return e,
    }
    e.pool.fee_pips = None;
    e
}
