//! Файл: venues/bsc_dex/quote/cycle_scan_uni.rs
//! Что делает: решения 563–566 (этап 5 DEX ↔ DEX, 4.3 проекта; С1, С7, С12, К14, Б2, Б6, Г3, Т4) — проход сигналов циклов
//! по ГРАФУ ВСЕЛЕННОЙ (оба экземпляра: без бирж — своя вселенная; с биржами — вселенная, засеянная рыночным реестром,
//! З1): изменившиеся пулы → поиск кругов через них (cycle_uni_find.rs, решение 668, один на оба режима) → память
//! кругов и ждущие (cycle_wait.rs) → база и сигнал по режимам (cycle_bases.rs: кошелёк — dex_dex.base_tokens и есть у кошелька, cycle_held.rs; займ —
//! при заданных dex_dex.lenders, DexCycle.flash) → сигналы по убыванию чистой прибыли в USD-монете сети.
//! - изменившиеся пулы и снимок графа — cycle_uni_graph.rs (суд С-5-1, Б2): метки снимаются до снимка под замком
//!   памяти; пул, чьи рёбра в снимке старше реестра или без глубины рынка, — в отложенные (не перебирается по старому
//!   снимку; его круги в памяти ждут); первый проход — все пулы графа (срок — dex_dex.enum_max_ms, остаток — дальше);
//!   пулы, которым не хватило срока, идут в следующем проходе первыми (cycle_uni_find.rs);
//! - каждый токен круга (и база, С7) — проверен на налоги 0/0/0 (иначе круг ждёт проверки — S0w, Б6) и не в
//!   coin.blocked (С6; ждёт снятия);
//! - пределы перебора dex_dex.enum_max_branches / dex_dex.enum_max_ms не заданы — прохода нет, причина NotConfigured
//!   (4.1.5: сигналы с причиной, Н16); число отрезанного — в итог прохода (cycle_tally.rs uni, журнал core.cycle_scan);
//! - решение 606: ярус круга по оценке его сторон (cycle_uni_grade.rs) — плохие не считаются, ждущие — после годных.
//!
//! Счёт — в потоке счёта ярусом Background (venue.rs dex_cycles: cpu_budget::scope + quote/cpu.rs run).
//! Кто вызывает: venue.rs (dex_cycles); тесты (tests/dexdex_scan_uni.rs).
//! От чего зависит: quote/{cycle_uni_find, cycle_wait, cycle_bases, usd_anchor, usd_path, cycle_rate,
//! cycle_scan, cycle_tally, cycle_audit, route_cache}.rs, pools/{graph_read, registry_peer}.rs, exec/flash/mod.rs.
//! Настройки: dex_dex.enabled, dex_dex.max_cycle_len, dex_dex.max_cycles, dex_dex.enum_max_branches, dex_dex.enum_max_ms,
//! dex_dex.base_tokens, dex_dex.lenders, dex_dex.min_profit_usd (порядок), money.max_per_trade_usd (пара DEX ↔ DEX — 665),
//! dex.native_wrapped, dex.route_max_hops [bsc_dex]; coin.blocked [монета]. Решение 579, этап 3: базы отбора и курс —
//! bases_liquid.rs (касса place_cash.rs, составная оценка).

use std::collections::{HashMap, HashSet};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{FlashInfo, PoolRef};
use crate::gateway::errors::GatewayResult;

use super::super::exec::flash;
use super::super::pools::graph::Graph;
use super::cycle::CycleSignal;
use super::cycle_bases::Pass;
use super::cycle_tally::Lost;
use super::cycle_uni_find::{self, Caps};
use super::cycle_wait::{Events, Memory};
use super::{Quoting, cycle_audit, cycle_rate, cycle_scan, cycle_tally, cycle_uni_calc, cycle_uni_grade, usd_anchor, usd_path};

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
    // Поколение — до чтения настроек: сменились по ходу — память кругов (cycle_uni_memo.rs) увидит другое и посчитает заново.
    let settings = ctx.settings.generation();
    let (max_len, max_cycles) = cycle_scan::limits(ctx)?;
    let branches = ctx.int("dex_dex.enum_max_branches")?;
    let ms = ctx.int("dex_dex.enum_max_ms")?;
    let cap_usd = super::cycle_bases_gate::cap_usd(ctx)?;
    let memory = super::cycle_wait::memory_cap(ctx, max_cycles)?;
    let anchor = usd_anchor::of(q).await?;
    // Б2 (суд С-5-1): метки изменений — до снимка и под замком памяти прохода (cycle_uni_graph.rs).
    let mut m = mem.lock().await;
    let mut parts = super::cycle_uni_parts::Parts::default(); // решение 668: время каждой части прохода
    let prep = super::cycle_uni_graph::prepare(q, &mut m, own, anchor.dec)?;
    let (g, by_ref): (&Graph, &HashMap<PoolRef, Vec<usize>>) = (&prep.snap, &prep.by_ref);
    let mut rates = cycle_rate::Rates::new_split(g, &q.reg).graded(q.checks.clone());
    parts.lap("graph");
    let block = q.heads.latest().map_or(0, |h| h.number);
    let now = Events { checks: q.checks.generation(), settings, graph: q.reg.version(), block, gas };
    let lenders = flash::lenders(ctx).unwrap_or_default();
    let bases = ctx.settings.addresses("dex_dex.base_tokens", ctx.at()).unwrap_or_default();
    // Суды С-8-3, С-8-5: предел кругов — на каждую базу base_tokens (+ один общий на прочие базы займа); память —
    // dex_dex.max_cycles_memory лучших по тому же правилу (вытесненный из расчёта круг не теряется).
    // Решение 579, этап 3 (A2, A3): предел — на каждую базу отбора (касса ∪ резервы кредиторов ∪ base_tokens).
    let cash = super::super::place_cash::of(ctx.place.id).held();
    let listed = super::bases_liquid::selection(ctx, cash.keys().copied()).into_iter().collect();
    let per_base = super::cycle_wait::BaseSet { listed, loan: !lenders.is_empty() };
    // Решение 668: круги прохода — прямым поиском (cycle_uni_find.rs), чтобы за проход прошли все изменившиеся пулы.
    let caps = Caps { len: max_len, branches, ms, cycles: max_cycles, memory };
    let did = cycle_uni_find::run(q, &prep, &mut rates, &mut m, &per_base, &caps);
    let graded = cycle_uni_grade::mark(ctx, g, by_ref, &mut rates, &mut m); // решение 606
    let keys = m.due(&now, (max_cycles, memory), &per_base);
    parts.lap("find");
    // Суд С-8-1 (Н1): тикеры безымянных токенов кругов — symbol() одной пачкой Multicall3 (pools/universe_meta.rs).
    let toks: Vec<Address> = keys.iter().filter_map(|k| m.kept.get(k)).flat_map(|k| k.steps.iter().map(|s| s.1)).collect();
    super::super::pools::universe_meta::names(ctx, &q.tokens, toks).await;
    parts.lap("names");
    let ladder = usd_path::Ladder::new(ctx, g, anchor.token)?;
    let liquid = super::bases_liquid::Liquid::new(ctx, &ladder);
    let wn = ctx.addr("dex.native_wrapped").ok();
    // Суды С-8-1 (Б1), С-8-2: базы на кошельках «DEX ↔ DEX» — раз на блок одной пачкой (cycle_held.rs).
    super::cycle_held::refresh(q, &mut m).await;
    let held: super::cycle_held::Held = m.held.as_ref().map_or(Ok(None), |(_, h)| h.clone());
    parts.lap("held");
    let audit = cycle_audit::Audit::start(ctx);
    let mut pass = Pass {
        q,
        g,
        rates: &rates,
        ladder: &ladder,
        anchor,
        audit: &audit,
        gas,
        tip: cycle_scan::tip_bnb(ctx),
        cap_usd,
        native: None,
        sure: true,
        bases: &bases,
        held: held.as_ref().ok().and_then(|h| h.as_ref()),
        lenders: &lenders,
        block,
        liquid: &liquid,
        cash: &cash,
        told: Default::default(),
    };
    // Решение 720: курс натива нужен каждому кругу — его пулы проверяются первыми.
    let nat = wn.and_then(|w| pass.priced(w, super::super::num::BNB_DECIMALS, Decimal::ONE));
    (pass.native, pass.sure) = (nat.map(|x| x.0), nat.is_some_and(|x| x.1));
    if let Some(w) = wn.filter(|_| !pass.sure) {
        liquid.needs(w);
    }
    let (mut lost, picked): (Vec<Lost>, u64) = (Vec::new(), keys.len() as u64);
    let jobs = cycle_uni_calc::jobs(q, &prep, &mut m, keys, &now, &mut lost).await;
    parts.lap("gate");
    cycle_uni_calc::lend(&pass, &jobs).await;
    parts.lap("lenders");
    let sum = cycle_uni_calc::run(&pass, jobs, &mut m, &now).await;
    pass.publish();
    m.asks = liquid.asks();
    parts.lap("calc");
    lost.extend(sum.lost);
    let mut out: Vec<UniSignal> = sum.picks.into_iter().map(|p| UniSignal { sig: p.sig, flash: p.flash, usd: p.usd }).collect();
    let mut t = cycle_tally::Tally::uni("вселенная", did.found, did.ms, picked, did.cut);
    t.graded(graded);
    lost.into_iter().for_each(|l| t.lost(l));
    out.iter().for_each(|s| t.signal(&s.sig));
    if let Err(why) = &held {
        t.note(format!("базы режима кошелька не сверены с кошельками «DEX ↔ DEX» (не ограничены): {why}"));
    }
    let mut line = t.line();
    line.0.push_str(&did.text);
    parts.told(&mut line, (sum.known, sum.threads));
    super::bases_convert::told(&liquid, &mut line);
    if let Some(d) = line.1.as_object_mut() {
        d.insert("enum".into(), did.data);
    }
    cycle_tally::remember(&ctx.venue().0, vec![line]);
    out.sort_by(|a, b| b.usd.unwrap_or(Decimal::MIN).cmp(&a.usd.unwrap_or(Decimal::MIN)));
    Ok(out)
}
