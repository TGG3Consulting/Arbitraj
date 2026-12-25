//! Файл: venues/bsc_dex/quote/cycle_uni_calc.rs
//! Что делает: решение 668 — расчёт отобранных кругов прохода вселенной (вынесен из cycle_scan_uni.rs, где круги считались
//! по одному, а кредиторы читались по одному токену). По порядку:
//! 1) jobs — путь круга по текущему графу, налоги и чёрный список, decimals;
//! 2) книги займа всех баз — одной пачкой на блок (flash_book.rs warm);
//! 3) неизменившиеся круги — из памяти (cycle_uni_memo.rs); ждавшие своего события считаются всегда;
//! 4) прочие — параллельно в своих потоках (cycle_uni_spread.rs); настройки dex_dex.runtime_threads нет — подряд.
//!
//! Режим кошелька не считается, если у всех кошельков строки «DEX ↔ DEX» допущен заёмщик (cycle_held.rs loan_only).
//! Строгий отсев круга без плюса — раньше: cycle_short.rs и cycle_scan.rs signal (ρ).
//! Кто вызывает: quote/cycle_scan_uni.rs. От чего зависит: quote/{cycle_bases, cycle_opt, cycle_uni_memo, cycle_held,
//! cycle_uni_spread, cycle_wait, flash_book, route_cache}.rs. Настройки: dex_dex.universe_batch [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::PoolRef;

use super::super::check::state::PoolFacts;
use super::super::pools::graph::Graph;
use super::cycle_bases::{Pass, Pick};
use super::cycle_tally::Lost;
use super::cycle_uni_graph::Prepared;
use super::cycle_wait::{Events, Kind, Memory};
use super::route_paths::{RoutePath, Step};
use super::{Quoting, cycle_held, cycle_opt, cycle_scan, cycle_uni_grade, cycle_uni_memo, cycle_uni_spread, flash_book, route_cache};

/// Круг к расчёту; facts — итоги проверок его пулов на начало расчёта (cycle_uni_memo.rs).
pub struct Job {
    key: Vec<u8>,
    path: RoutePath,
    pub(super) dec: HashMap<Address, u8>,
    facts: Vec<Arc<PoolFacts>>,
}

/// Итог круга.
#[derive(Default)]
pub(super) struct Out {
    picks: Vec<Pick>,
    wait: Option<Kind>,
    lost: Vec<Lost>,
}

/// Что посчитано; known — кругов из памяти.
#[derive(Default)]
pub struct Sum {
    pub picks: Vec<Pick>,
    pub lost: Vec<Lost>,
    pub known: usize,
    pub threads: usize,
}

/// Шаги памяти (пул, токен входа) → путь по текущему графу. None — пул ушёл из графа. Ошибок нет.
fn resolve(g: &Graph, by_ref: &HashMap<PoolRef, Vec<usize>>, steps: &[(PoolRef, Address)]) -> Option<RoutePath> {
    let n = steps.len();
    let mut out = Vec::with_capacity(n);
    for (k, (r, t)) in steps.iter().enumerate() {
        let next = steps[(k + 1) % n].1;
        let i = cycle_uni_grade::edge_at(g, by_ref, r, *t, next)?;
        out.push(Step { edge: g.edge(i).clone(), token_in: *t, token_out: next });
    }
    Some(RoutePath { steps: out })
}

/// Круги `keys` — к расчёту; ушедшие и ждущие проверки — сразу в память, причины — в `lost`. Ошибок нет.
pub async fn jobs(q: &Quoting, p: &Prepared, m: &mut Memory, keys: Vec<Vec<u8>>, now: &Events, lost: &mut Vec<Lost>) -> Vec<Job> {
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let Some(steps) = m.kept.get(&key).map(|k| k.steps.clone()) else {
            continue;
        };
        let Some(path) = resolve(&p.snap, &p.by_ref, &steps) else {
            // Пул круга отложен (снимок отстаёт, нет глубины рынка) — круг ждёт; иначе пул ушёл — круг уходит.
            if !steps.iter().any(|(p, _)| m.pending.contains_key(p)) {
                m.kept.remove(&key);
            }
            continue;
        };
        let path = if p.hydrated { route_cache::hydrate(&q.reg, &[path]).pop() } else { Some(path) };
        let Some(path) = path else {
            m.kept.remove(&key);
            continue;
        };
        match super::cycle_bases::gate(&q.ctx, q, &path) {
            Err(None) => {
                lost.push(Lost::Tax("налог токена круга не 0".into()));
                m.kept.remove(&key);
            }
            Err(Some(w)) => m.settle(&key, Some(w), now),
            Ok(()) => match cycle_scan::decimals(q, &path).await {
                Ok(dec) => out.push(Job { key, facts: cycle_uni_memo::facts(q, &path), path, dec }),
                Err(e) => lost.push(Lost::Decimals(e.message)),
            },
        }
    }
    out
}

/// Расчёт одного круга в режимах `modes`. Ошибок нет.
pub(super) async fn one(p: &Pass<'_>, j: &Job, modes: [bool; 2]) -> Out {
    let work = async {
        let mut out = Out::default();
        for flash in [false, true].into_iter().filter(|f| modes[usize::from(*f)]) {
            let (pick, wait, lost) = p.choose(&j.path, &j.dec, flash).await;
            out.wait = out.wait.or(wait);
            out.lost.extend(lost);
            out.picks.extend(pick);
        }
        out
    };
    cycle_opt::circle(work).await
}

/// Книги займа всех баз кругов — в память этого блока. Сбой узла не ошибка: круг прочитает свою базу сам. Ошибок нет.
pub async fn lend(p: &Pass<'_>, jobs: &[Job]) {
    let bases = Vec::from_iter(jobs.iter().flat_map(|j| j.dec.keys().copied()).collect::<HashSet<Address>>());
    // Одна пачка — не больше вызовов, чем у прочих служб вселенной.
    let batch = p.q.ctx.int("dex_dex.universe_batch").ok().and_then(|n| usize::try_from(n).ok());
    let part = batch.map_or(bases.len(), |n| n / (p.lenders.len() * 2).max(1)).max(1);
    for list in bases.chunks(part).filter(|_| !p.lenders.is_empty()) {
        let _ = flash_book::warm(&p.q.ctx, p.lenders, list, p.block).await;
    }
}

/// Расчёт кругов (см. шапку, 3–4): сигналы, причины, числа. Ошибок нет.
pub async fn run(p: &Pass<'_>, jobs: Vec<Job>, m: &mut Memory, now: &Events) -> Sum {
    let loan = !p.lenders.is_empty();
    let modes = [!(loan && cycle_held::loan_only(&p.q.ctx)), loan];
    let (mut sum, mut prices, at) = (Sum::default(), cycle_uni_memo::Prices::default(), cycle_uni_memo::At::of(p, modes, now.settings));
    let old = std::mem::take(&mut m.done);
    let mut todo: Vec<(Job, Option<Out>)> = Vec::new();
    for j in jobs {
        let waited = m.kept.get(&j.key).is_some_and(|k| k.wait.is_some());
        let known = old.get(&j.key).filter(|_| !waited).and_then(|d| d.again(p, &j.path, (&j.facts[..], &at), &mut prices));
        sum.known += usize::from(known.is_some());
        // Как у полного расчёта: прибыль съел только газ — круг ждёт цены ниже.
        let gas = |x: &Pick| x.sig.gross_profit > Decimal::ZERO && x.usd.is_some_and(|u| u <= Decimal::ZERO);
        let wait = |v: &[Pick]| v.iter().any(gas).then_some(Kind::Gas(p.gas));
        todo.push((j, known.map(|picks| Out { wait: wait(&picks), picks, lost: Vec::new() })));
    }
    let fresh: Vec<usize> = (0..todo.len()).filter(|&i| todo[i].1.is_none()).collect();
    sum.threads = cycle_uni_spread::spread(p, &mut todo, &fresh, modes);
    for (j, out) in todo {
        let out = match out {
            Some(out) => out,
            None => one(p, &j, modes).await,
        };
        let good = out.picks.iter().any(|x| x.usd.is_some_and(|u| u > Decimal::ZERO));
        if let Some(d) = cycle_uni_memo::keep(p, &j.path, (j.facts, &at), &out.picks, &mut prices) {
            m.done.insert(j.key.clone(), d);
        }
        m.settle(&j.key, if good { None } else { out.wait }, now);
        sum.picks.extend(out.picks);
        sum.lost.extend(out.lost);
    }
    sum
}
