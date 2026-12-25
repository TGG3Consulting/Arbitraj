//! Файл: venues/bsc_dex/quote/cycle_scan_uni.rs
//! Что делает: решения 563–566 (этап 5 DEX ↔ DEX, 4.3 проекта; С1, С7, С12, К14, Б2, Б6, Г3, Т4) — проход сигналов циклов
//! по ГРАФУ ВСЕЛЕННОЙ (оба экземпляра: без бирж — своя вселенная; с биржами — вселенная, засеянная рыночным реестром,
//! З1): изменившиеся пулы → перебор кругов через них (cycle_enum.rs, «лучшим первым», один на оба режима) → память
//! кругов и ждущие (cycle_wait.rs) → база и сигнал по режимам (cycle_bases.rs: кошелёк — dex_dex.base_tokens и есть у кошелька, cycle_held.rs; займ —
//! при заданных dex_dex.lenders, DexCycle.flash) → сигналы по убыванию чистой прибыли в USD-монете сети.
//! - изменившиеся пулы и снимок графа — cycle_uni_graph.rs (суд С-5-1, Б2): метки снимаются до снимка под замком
//!   памяти; пул, чьи рёбра в снимке старше реестра или без глубины рынка, — в отложенные (не перебирается по старому
//!   снимку; его круги в памяти ждут); первый проход — все пулы графа (срок — dex_dex.enum_max_ms, остаток — дальше);
//!   отрезанное пределом ветвей до следующего события пула не возвращается (число — в итоге прохода);
//! - каждый токен круга (и база, С7) — проверен на налоги 0/0/0 (иначе круг ждёт проверки — S0w, Б6) и не в
//!   coin.blocked (С6; ждёт снятия);
//! - пределы перебора dex_dex.enum_max_branches / dex_dex.enum_max_ms не заданы — прохода нет, причина NotConfigured
//!   (4.1.5: сигналы с причиной, Н16); число отрезанного — в итог прохода (cycle_tally.rs uni, журнал core.cycle_scan);
//! - решение 606: ярус круга по оценке его сторон (cycle_uni_grade.rs) — плохие не считаются, ждущие — после годных.
//!
//! Счёт — в потоке счёта ярусом Background (venue.rs dex_cycles: cpu_budget::scope + quote/cpu.rs run).
//! Кто вызывает: venue.rs (dex_cycles); тесты (tests/dexdex_scan_uni.rs).
//! От чего зависит: quote/{cycle_enum, cycle_bound, cycle_wait, cycle_bases, usd_anchor, usd_path, cycle_rate,
//! cycle_scan, cycle_tally, cycle_audit, route_cache}.rs, pools/{graph_read, registry_peer}.rs, exec/flash/mod.rs.
//! Настройки: dex_dex.enabled, dex_dex.max_cycle_len, dex_dex.max_cycles, dex_dex.enum_max_branches, dex_dex.enum_max_ms,
//! dex_dex.base_tokens, dex_dex.lenders, dex_dex.min_profit_usd (порядок), money.max_per_trade_usd (пара DEX ↔ DEX — 665),
//! dex.native_wrapped, dex.route_max_hops [bsc_dex]; coin.blocked [монета]. Решение 579, этап 3: базы отбора и курс —
//! bases_liquid.rs (касса place_cash.rs, составная оценка).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{FlashInfo, PoolRef};
use crate::gateway::errors::GatewayResult;

use super::super::exec::flash;
use super::super::pools::graph::Graph;
use super::cycle::CycleSignal;
use super::cycle_bases::Pass;
use super::cycle_enum::{self, Limits};
use super::cycle_tally::Lost;
use super::cycle_wait::{Events, Memory};
use super::route_paths::{RoutePath, Step};
use super::{Quoting, cycle_audit, cycle_bound, cycle_rate, cycle_scan, cycle_tally, cycle_uni_grade, route_cache, usd_anchor, usd_path};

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
    let cap_usd = super::cycle_bases_gate::cap_usd(ctx)?;
    let anchor = usd_anchor::of(q).await?;
    // Б2 (суд С-5-1): метки изменений — до снимка и под замком памяти прохода (cycle_uni_graph.rs).
    let mut m = mem.lock().await;
    let prep = super::cycle_uni_graph::prepare(q, &mut m, own, anchor.dec)?;
    let (g, hydrated, by_ref): (&Graph, bool, &HashMap<PoolRef, Vec<usize>>) = (&prep.snap, prep.hydrated, &prep.by_ref);
    let started = Instant::now();
    let mut rates = cycle_rate::Rates::new_split(g, &q.reg).graded(q.checks.clone());
    let mut bounds = cycle_bound::Bounds::new(g);
    m.drop_changed(&prep.now);
    let starts: Vec<usize> = prep.now.iter().filter_map(|r| by_ref.get(r)).flatten().copied().collect();
    let lim = Limits { max_len, branches, deadline: started + Duration::from_millis(ms) };
    let (found, st, left) = cycle_enum::run(ctx, g, (&mut rates, &mut bounds), &starts, &lim);
    // Не пройденные до срока — в отложенные с поколением 0 (перебираются на любом снимке).
    for &i in &left {
        let s = m.pending.entry(g.edge(i).entry.pool.reference.clone()).or_insert((0, 0));
        s.0 = 0;
    }
    for f in found {
        let steps = f.hops.iter().map(|&(i, t)| (g.edge(i).entry.pool.reference.clone(), t)).collect();
        m.found(f.key, steps, f.rate, f.deep);
    }
    let enum_ms = started.elapsed().as_millis() as u64;
    let block = q.heads.latest().map_or(0, |h| h.number);
    let now = Events { checks: q.checks.generation(), settings: ctx.settings.generation(), graph: q.reg.version(), block, gas };
    let lenders = flash::lenders(ctx).unwrap_or_default();
    let bases = ctx.settings.addresses("dex_dex.base_tokens", ctx.at()).unwrap_or_default();
    // Суды С-8-3, С-8-5: предел кругов — на каждую базу base_tokens (+ один общий на прочие базы займа); память —
    // dex_dex.max_cycles_memory лучших по тому же правилу (вытесненный из расчёта круг не теряется).
    // Решение 579, этап 3 (A2, A3): предел — на каждую базу отбора (касса ∪ резервы кредиторов ∪ base_tokens).
    let cash = super::super::place_cash::of(ctx.place.id).held();
    let listed = super::bases_liquid::selection(ctx, cash.keys().copied()).into_iter().collect();
    let per_base = super::cycle_wait::BaseSet { listed, loan: !lenders.is_empty() };
    let graded = cycle_uni_grade::mark(ctx, g, by_ref, &mut rates, &mut m); // решение 606
    let keys = m.due(&now, (max_cycles, super::cycle_wait::memory_cap(ctx, max_cycles)?), &per_base);
    // Суд С-8-1 (Н1): тикеры безымянных токенов кругов — symbol() одной пачкой Multicall3 (pools/universe_meta.rs).
    let toks: Vec<Address> = keys.iter().filter_map(|k| m.kept.get(k)).flat_map(|k| k.steps.iter().map(|s| s.1)).collect();
    super::super::pools::universe_meta::names(ctx, &q.tokens, toks).await;
    let ladder = usd_path::Ladder::new(ctx, g, anchor.token)?;
    let liquid = super::bases_liquid::Liquid::new(ctx, g, &ladder);
    let wn = ctx.addr("dex.native_wrapped").ok();
    // Суды С-8-1 (Б1), С-8-2: базы на кошельках «DEX ↔ DEX» — раз на блок одной пачкой (cycle_held.rs).
    super::cycle_held::refresh(q, &mut m).await;
    let held: super::cycle_held::Held = m.held.as_ref().map_or(Ok(None), |(_, h)| h.clone());
    let audit = cycle_audit::Audit::start(ctx);
    let mut pass = Pass {
        q, g, rates: &rates, ladder: &ladder, anchor, audit: &audit, gas, tip: cycle_scan::tip_bnb(ctx), cap_usd,
        native: None, bases: &bases, held: held.as_ref().ok().and_then(|h| h.as_ref()), lenders: &lenders, block,
        liquid: &liquid, cash: &cash,
    };
    pass.native = wn.and_then(|w| pass.price(w, super::super::num::BNB_DECIMALS, Decimal::ONE, false));
    let mut out: Vec<UniSignal> = Vec::new();
    let mut lost: Vec<Lost> = Vec::new();
    for key in &keys {
        let Some(steps) = m.kept.get(key).map(|k| k.steps.clone()) else { continue };
        let Some(path) = resolve(g, by_ref, &steps) else {
            // Пул круга отложен (снимок отстаёт, нет глубины рынка) — круг ждёт; иначе пул ушёл — круг уходит.
            if !steps.iter().any(|(p, _)| m.pending.contains_key(p)) {
                m.kept.remove(key);
            }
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
        let (mut wait, mut positive) = (None, false);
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
    t.graded(graded);
    lost.into_iter().for_each(|l| t.lost(l));
    out.iter().for_each(|s| t.signal(&s.sig));
    if let Err(why) = &held {
        t.note(format!("базы режима кошелька не сверены с кошельками «DEX ↔ DEX» (не ограничены): {why}"));
    }
    let mut line = t.line();
    super::bases_convert::told(&liquid, &mut line);
    if let Some(d) = line.1.as_object_mut() {
        d.insert("enum".into(), serde_json::json!({
            "changed": prep.changed, "lag": prep.lag, "starts": st.starts, "expanded": st.expanded, "pruned": st.pruned,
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
        let i = cycle_uni_grade::edge_at(g, by_ref, r, *t, next)?;
        out.push(Step { edge: g.edge(i).clone(), token_in: *t, token_out: next });
    }
    Some(RoutePath { steps: out })
}
