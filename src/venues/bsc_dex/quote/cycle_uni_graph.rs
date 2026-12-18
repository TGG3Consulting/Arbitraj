//! Файл: venues/bsc_dex/quote/cycle_uni_graph.rs
//! Что делает: решения 564, 572 (этап 5 DEX ↔ DEX; суд С-5-1 по review-5, Б1, Б2) — снимок графа вселенной и
//! изменившиеся пулы прохода cycle_scan_uni.rs, согласованно друг с другом:
//! - метки изменений снимаются ДО снимка и под замком памяти прохода (Б2): свои пулы (Universe.changed) ∪ изменения
//!   рынка (Registry::follow — она же ставит метки в фоновый граф вселенной) ∪ отложенные прошлым проходом;
//! - снимок: фоновый граф вселенной (служба идёт — владелец, graph_read::active) — последний опубликованный, без
//!   построения; иначе — кэш на версию реестра (как прежний путь при dex.graph_background = нет) с добавкой `bump`;
//! - точечное обновление рёбер (Б1, И1): рыночный пул без глубины рынка на текущем поколении ждёт в `no_depth`; как
//!   только рынок посчитал слот (peek книги рынка), пул метится в свой фоновый граф (перестраиваются только его рёбра)
//!   и растёт `bump` (кэш без владельца пересобирается сразу). Версия реестра вселенной от расчётов рынка не растёт;
//! - что перебирать (П3, суд С-5-2): у изменения — поколение пула В МОМЕНТ СНЯТИЯ (не текущее): снимок видит самое
//!   раннее снятое изменение пула — перебор сейчас; не видит самого позднего — ещё и в отложенные с ним (пул,
//!   меняющийся каждый блок, перебирается каждый проход по самому новому снимку, а не откладывается навсегда); пула
//!   нет в снимке, а глубина рынка не готова или владелец отстаёт, — в отложенные; его круги в памяти остаются (цена —
//!   свежая, hydrate). Пула нет в реестре или граф исключил его по своим правилам — уходит. Число отложенных из-за
//!   отставания снимка — в итог прохода (lag).
//!
//! Кто вызывает: quote/cycle_scan_uni.rs.
//! От чего зависит: pools/{graph, graph_read, registry, registry_peer, depth_book}.rs, quote/cycle_wait.rs, ctx.rs.
//! Настройки: через граф — dex.graph_background и настройки графа [bsc_dex].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::pools::graph::{self, Graph};
use super::super::pools::graph_read;
use super::Quoting;
use super::cycle_wait::Memory;

/// Снимок и что перебирать в этом проходе.
pub struct Prepared {
    pub snap: Arc<Graph>,
    pub hydrated: bool,
    pub by_ref: HashMap<PoolRef, Vec<usize>>,
    /// Изменённые пулы, перебираемые сейчас (их круги уходят из памяти и находятся заново).
    pub now: HashSet<PoolRef>,
    /// Сколько всего изменённых пулов пришло в проход и сколько отложено из-за отставания снимка (П3).
    pub changed: usize,
    pub lag: usize,
}

/// Готова ли глубина рыночного пула `r` на его текущем поколении. None — пул свой (не рыночный) или его нет. Ошибок нет.
fn market_depth(q: &Quoting, r: &PoolRef) -> Option<bool> {
    let peer = q.reg.peer().filter(|_| q.reg.is_peer(r))?;
    let e = q.reg.entry(r)?;
    Some(peer.depth().peek(r, e.state_gen).is_some())
}

/// Что делает: изменения и снимок (см. шапку). Принимает: котировку вселенной, память прохода (под замком), свои
/// изменённые пулы, decimals якоря. Возвращает: Prepared. Ошибки: как граф (StaleData, NotConfigured) — изменения
/// возвращаются в отложенные.
pub fn prepare(
    q: &Quoting,
    m: &mut Memory,
    own: &std::sync::Mutex<HashSet<PoolRef>>,
    dec: u8,
) -> GatewayResult<Prepared> {
    let ctx = &q.ctx;
    // П3 (суд С-5-2): у каждого изменения — поколение пула в момент снятия (свой пул — запись реестра, рыночный —
    // память follow); у отложенного — (самое раннее, самое позднее) из прошлых проходов.
    let mut changed: HashMap<PoolRef, (u64, u64)> = std::mem::take(&mut m.pending);
    let mut put = |r: PoolRef, g: u64| {
        let s = changed.entry(r).or_insert((g, g));
        *s = (s.0.min(g), s.1.max(g));
    };
    for r in std::mem::take(&mut *own.lock().unwrap_or_else(|p| p.into_inner())) {
        let g = q.reg.entry(&r).map_or(0, |e| e.state_gen);
        put(r, g);
    }
    for r in q.reg.follow(&mut m.seen) {
        let g = m.seen.get(&r).copied().unwrap_or(0);
        put(r, g);
    }
    let ready: Vec<PoolRef> = m.no_depth.iter().filter(|r| market_depth(q, r) == Some(true)).cloned().collect();
    if !ready.is_empty() {
        q.reg.graph_cache().bg().changes.mark_all(&ready);
        m.bump += 1;
        for r in &ready {
            m.no_depth.remove(r);
        }
    }
    let active = graph_read::active(ctx, &q.reg);
    let got = if active {
        graph_read::current(ctx, &q.reg, &q.tokens, dec)
    } else {
        graph::cached_as_of(ctx, &q.reg, &q.tokens, dec, q.reg.version() + m.bump)
    };
    let snap = match got {
        Ok(g) => g,
        Err(e) => {
            m.pending = changed;
            return Err(e);
        }
    };
    let mut by_ref: HashMap<PoolRef, Vec<usize>> = HashMap::new();
    for i in 0..snap.len() {
        by_ref.entry(snap.edge(i).entry.pool.reference.clone()).or_default().push(i);
    }
    if !m.started {
        m.started = true;
        for r in by_ref.keys() {
            changed.entry(r.clone()).or_insert((0, 0));
        }
    }
    let lagging = active && q.reg.graph_cache().bg().changes.lag().is_some();
    let total = changed.len();
    let mut now = HashSet::new();
    let mut lag = 0usize;
    for (r, (first, last)) in changed {
        if q.reg.entry(&r).is_none() {
            now.insert(r); // ушёл из реестра — его круги из памяти
            continue;
        }
        match by_ref.get(&r).map(|ids| ids.iter().map(|&i| snap.edge(i).entry.state_gen).min().unwrap_or(0)) {
            // Снимок видит самое раннее снятое изменение — перебор сейчас (по самому новому состоянию снимка); не видит
            // самого позднего — ещё и в отложенные с ним: пул, меняющийся каждый блок, перебирается каждый проход.
            Some(seen) => {
                if seen >= first {
                    now.insert(r.clone());
                } else {
                    lag += 1;
                }
                if seen < last {
                    let keep = if seen >= first { (last, last) } else { (first, last) };
                    m.pending.insert(r, keep);
                }
            }
            None => match market_depth(q, &r) {
                Some(false) => {
                    m.no_depth.insert(r.clone());
                    m.pending.insert(r, (first, last));
                }
                _ if lagging => {
                    lag += 1;
                    m.pending.insert(r, (first, last));
                }
                _ => {
                    now.insert(r);
                }
            },
        }
    }
    Ok(Prepared { snap, hydrated: active, by_ref, now, changed: total, lag })
}
