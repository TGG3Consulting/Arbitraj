//! Файл: venues/bsc_dex/quote/cycle_scan_uni.rs
//! Что делает: решения 563–566 (этап 5 DEX ↔ DEX, 4.3 проекта; С1, С7, С12, К14, Б2, Б6, Г3, Т4) — проход сигналов циклов
//! по ГРАФУ ВСЕЛЕННОЙ (оба экземпляра: без бирж — своя вселенная; с биржами — вселенная, засеянная рыночным реестром,
//! З1): изменившиеся пулы → перебор кругов через них (cycle_enum.rs, «лучшим первым», один на оба режима) → память
//! кругов и ждущие (cycle_wait.rs) → база и сигнал по режимам (cycle_bases.rs: кошелёк — dex_dex.base_tokens; займ —
//! при заданных dex_dex.lenders, DexCycle.flash) → сигналы по убыванию чистой прибыли в USD-монете сети.
//! - изменившиеся пулы: свои пулы вселенной (Universe.take_changed — universe_kick.rs) ∪ изменения рынка
//!   (Registry::follow — метки в свой фоновый граф, 4.1.4а п. 4) ∪ не пройденные до срока прошлого прохода; первый
//!   проход — все пулы графа (полный перебор, срок — dex_dex.enum_max_ms, остаток — в следующие проходы); изменённый
//!   пул, которого нет в снимке графа (рынок ещё не посчитал глубину на новом поколении), — тоже в следующий проход;
//! - каждый токен круга (и база, С7) — проверен на налоги 0/0/0 (иначе круг ждёт проверки — S0w, Б6) и не в
//!   coin.blocked (С6; ждёт снятия);
//! - пределы перебора dex_dex.enum_max_branches / dex_dex.enum_max_ms не заданы — прохода нет, причина NotConfigured
//!   (4.1.5: сигналы с причиной, Н16); число отрезанного — в итог прохода (cycle_tally.rs uni, журнал core.cycle_scan).
//!
//! Счёт — в потоке счёта ярусом Background (venue.rs dex_cycles: cpu_budget::scope + quote/cpu.rs run).
//! Кто вызывает: venue.rs (dex_cycles); тесты (tests/dexdex_scan_uni.rs).
//! От чего зависит: quote/{cycle_enum, cycle_bound, cycle_wait, cycle_bases, usd_anchor, usd_path, cycle_rate,
//! cycle_scan, cycle_tally, cycle_audit, route_cache}.rs, pools/{graph_read, registry_peer}.rs, exec/flash/mod.rs.
//! Настройки: dex_dex.enabled, dex_dex.max_cycle_len, dex_dex.max_cycles, dex_dex.enum_max_branches, dex_dex.enum_max_ms,
//! dex_dex.base_tokens, dex_dex.lenders, dex_dex.min_profit_usd (порядок), money.max_per_trade_usd,
//! dex.native_wrapped, dex.route_max_hops [bsc_dex]; coin.blocked [монета].

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{FlashInfo, PoolRef};
use crate::gateway::errors::GatewayResult;

use super::super::exec::flash;
use super::super::pools::graph::Graph;
use super::super::pools::graph_read;
use super::cycle::CycleSignal;
use super::cycle_bases::Pass;
use super::cycle_enum::{self, Limits};
use super::cycle_tally::Lost;
use super::cycle_wait::{Events, Memory};
use super::route_paths::{RoutePath, Step};
use super::{Quoting, cycle_audit, cycle_bound, cycle_rate, cycle_scan, cycle_tally, route_cache, usd_anchor, usd_path};

/// Сигнал вселенной: сигнал, займ (None — режим кошелька), чистая прибыль в USD-монете сети.
pub struct UniSignal {
    pub sig: CycleSignal,
    pub flash: Option<FlashInfo>,
    pub usd: Option<Decimal>,
}

/// Что делает: проход (см. шапку). Принимает: котировку вселенной, цену газа (wei), память прохода площадки, свои
/// изменившиеся пулы (Universe.changed — забираются после проверок). Возвращает: сигналы. Ошибки: NotConfigured (пределы, якорь, money.max_per_trade_usd), StaleData
/// (граф), узел (decimals).
pub async fn scan(
    q: &Quoting,
    gas: U256,
    mem: &tokio::sync::Mutex<Memory>,
    own: &std::sync::Mutex<HashSet<PoolRef>>,
) -> GatewayResult<Vec<UniSignal>> {
    let ctx = &q.ctx;
    if !cycle_scan::enabled(ctx) {
        return Ok(Vec::new());
    }
    let (max_len, max_cycles) = cycle_scan::limits(ctx)?;
    let branches = ctx.int("dex_dex.enum_max_branches")?;
    let ms = ctx.int("dex_dex.enum_max_ms")?;
    let cap_usd = ctx.dec("money.max_per_trade_usd")?;
    let anchor = usd_anchor::of(q).await?;
    let (snap, hydrated) = graph_read::graph_for(ctx, &q.reg, &q.tokens, anchor.dec)?;
    let g: &Graph = &snap;
    let started = Instant::now();
    let mut rates = cycle_rate::Rates::new_split(g, &q.reg);
    let mut bounds = cycle_bound::Bounds::new(g);
    let mut by_ref: HashMap<PoolRef, Vec<usize>> = HashMap::new();
    for i in 0..g.len() {
        by_ref.entry(g.edge(i).entry.pool.reference.clone()).or_default().push(i);
    }
    let mut m = mem.lock().await;
    // Свои изменения забираются только здесь — после проверки настроек, якоря и графа (отказ их не теряет).
    let mut changed: HashSet<PoolRef> = std::mem::take(&mut *own.lock().unwrap_or_else(|p| p.into_inner()));
    changed.extend(q.reg.follow(&mut m.seen));
    changed.extend(std::mem::take(&mut m.pending));
    if !m.started {
        m.started = true;
        changed.extend(by_ref.keys().cloned());
    }
    m.drop_changed(&changed);
    let starts: Vec<usize> = changed.iter().filter_map(|r| by_ref.get(r)).flatten().copied().collect();
    let lim = Limits { max_len, branches, deadline: started + Duration::from_millis(ms) };
    let (found, st, left) = cycle_enum::run(ctx, g, (&mut rates, &mut bounds), &starts, &lim);
    m.pending = left.iter().map(|&i| g.edge(i).entry.pool.reference.clone()).collect();
    // Изменённый пул есть в реестре, но не в графе (глубина рыночного пула на новом поколении ещё не посчитана рынком —
    // И1, снимок графа отстаёт) — в следующий проход: его круги ушли из памяти и иначе не нашлись бы до нового события.
    m.pending.extend(changed.iter().filter(|r| !by_ref.contains_key(*r) && q.reg.contains(r)).cloned());
    for f in found {
        let steps = f.hops.iter().map(|&(i, t)| (g.edge(i).entry.pool.reference.clone(), t)).collect();
        m.found(f.key, steps, f.rate, f.deep);
    }
    let enum_ms = started.elapsed().as_millis() as u64;
    let block = q.heads.latest().map_or(0, |h| h.number);
    let now = Events { checks: q.checks.generation(), settings: ctx.settings.generation(), graph: q.reg.version(), block, gas };
    let keys = m.due(&now, max_cycles);
    let ladder = usd_path::Ladder::new(ctx, g, anchor.token)?;
    let wn = ctx.addr("dex.native_wrapped").ok();
    let lenders = flash::lenders(ctx).unwrap_or_default();
    let bases = ctx.settings.addresses("dex_dex.base_tokens", ctx.at()).unwrap_or_default();
    let audit = cycle_audit::Audit::start(ctx);
    let mut pass = Pass {
        q, g, rates: &rates, ladder: &ladder, anchor, audit: &audit, gas, tip: cycle_scan::tip_bnb(ctx), cap_usd,
        native: None, bases: &bases, lenders: &lenders, block,
    };
    pass.native = wn.and_then(|w| pass.price(w, super::super::num::BNB_DECIMALS, Decimal::ONE, false));
    let mut out: Vec<UniSignal> = Vec::new();
    let mut lost: Vec<Lost> = Vec::new();
    for key in &keys {
        let Some(path) = m.kept.get(key).and_then(|k| resolve(g, &by_ref, &k.steps)) else {
            m.kept.remove(key);
            continue;
        };
        let path = if hydrated { route_cache::hydrate(&q.reg, &[path]).pop() } else { Some(path) };
        let Some(path) = path else {
            m.kept.remove(key);
            continue;
        };
        match super::cycle_bases::gate(ctx, q, &path) {
            Err(None) => {
                lost.push(Lost::Tax("налог токена круга не 0".into()));
                m.kept.remove(key);
                continue;
            }
            Err(Some(w)) => {
                m.settle(key, Some(w), &now);
                continue;
            }
            Ok(()) => {}
        }
        let dec = match cycle_scan::decimals(q, &path).await {
            Ok(d) => d,
            Err(e) => {
                lost.push(Lost::Decimals(e.message));
                continue;
            }
        };
        let mut wait = None;
        let mut positive = false;
        for fl in [false, true] {
            if fl && lenders.is_empty() {
                continue;
            }
            let (pick, w, l) = pass.choose(&path, &dec, fl).await;
            wait = wait.or(w);
            lost.extend(l);
            if let Some(p) = pick {
                positive |= p.usd.is_some_and(|u| u > Decimal::ZERO);
                out.push(UniSignal { sig: p.sig, flash: p.flash, usd: p.usd });
            }
        }
        m.settle(key, if positive { None } else { wait }, &now);
    }
    let mut t = cycle_tally::Tally::uni("вселенная", st.found, enum_ms, keys.len() as u64, (st.cut, st.cut_pools));
    lost.into_iter().for_each(|l| t.lost(l));
    out.iter().for_each(|s| t.signal(&s.sig));
    let mut line = t.line();
    if let Some(d) = line.1.as_object_mut() {
        d.insert("enum".into(), serde_json::json!({
            "changed": changed.len(), "starts": st.starts, "expanded": st.expanded, "pruned": st.pruned,
            "cut": st.cut, "cut_pools": st.cut_pools, "timed_out": st.timed_out, "left": m.pending.len(),
            "max_per_pool": st.max_per_pool, "kept": m.kept.len(), "waiting": m.waiting(),
        }));
    }
    cycle_tally::remember(&ctx.venue().0, vec![line]);
    out.sort_by(|a, b| b.usd.unwrap_or(Decimal::MIN).cmp(&a.usd.unwrap_or(Decimal::MIN)));
    Ok(out)
}

/// Шаги памяти (пул, токен входа) → путь по текущему графу. None — пул ушёл из графа. Ошибок нет.
fn resolve(g: &Graph, by_ref: &HashMap<PoolRef, Vec<usize>>, steps: &[(PoolRef, Address)]) -> Option<RoutePath> {
    let n = steps.len();
    let mut out = Vec::with_capacity(n);
    for (k, (r, t)) in steps.iter().enumerate() {
        let next = steps[(k + 1) % n].1;
        let i = *by_ref.get(r)?.iter().find(|&&i| {
            let e = g.edge(i);
            (e.a == *t && e.b == next) || (e.b == *t && e.a == next)
        })?;
        out.push(Step { edge: g.edge(i).clone(), token_in: *t, token_out: next });
    }
    Some(RoutePath { steps: out })
}
