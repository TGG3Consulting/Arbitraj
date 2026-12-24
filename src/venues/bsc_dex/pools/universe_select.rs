//! Файл: venues/bsc_dex/pools/universe_select.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.3 проекта, Б4, Н7) — наполнение вход-фильтра проверок вселенной
//! (Universe.selected → Pools.only): пулы и токены кругов, ОТОБРАННЫХ ранжированием (quote/cycle_rank.rs top — тот же
//! отбор dex_dex.max_cycles лучших по курсу круга на базовую, что у прохода циклов) на графе вселенной. Задачи проверок
//! (сверка с квотером, налоги, крючки, пробы через исполнитель) тогда проверяют только их — лениво, не десятки тысяч
//! пулов. Этап 5: к отбору добавляются пулы и токены ждущих кругов «проверка» (quote/cycle_wait.rs subjects, S0w) —
//! их проверка будит ждущий круг (поколение итогов проверок).
//! Решение 606 (606-1): места, занятые кругами с плохой стороной (cycle_grade.rs), добираются лучшими НЕ плохими — сверх
//! списка не больше кругов, чем плохих в нём; плохие остаются (их исправит только перепроверка). Плохих нет — список прежний.
//! Пересчёт — по событию вселенной (universe_kick.rs будит), не чаще раза в dex.quoter_check_s (чаще сверка всё равно
//! не идёт; в стартовой фазе сеанса — раньше, решение 635: universe_first_pick.rs); счёт — поток счёта (quote/cpu.rs, ярус Background); новые пулы/токены набора — очередям проверок
//! (Recheck::coins — налоги, крючки, сверка). Ошибка отбора (не заданы пределы, база) — набор прежний, причина — в
//! журнал dex.universe (по разу на текст).
//! Налоги монет вселенной — цикл check/tax_cycle.rs на Pools вселенной со списком отобранных токенов (перезапуск при
//! новых токенах отбора). Кто вызывает: pools/universe_live.rs.
//! От чего зависит: universe_link.rs (quoting_of), quote/{cycle_scan (limits, rank_cap), cycle_rank, cycle_rate, cpu}.rs,
//! pools/{graph_read, only, universe_first_pick}.rs.
//! Решение 579, этап 3 (A2): базы отбора — quote/bases_liquid.rs selection (касса, резервы кредиторов, base_tokens).
//! Настройки: dex_dex.base_tokens, dex_dex.max_cycle_len, dex_dex.max_cycles, dex_dex.rank_max_cycles, dex.quoter_check_s
//! [bsc_dex].

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::Address;
use tokio::sync::Notify;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::{Urgency, scope};
use crate::storage::journal::Level;

use super::super::check::tax_cycle;
use super::super::parts::Parts;
use super::super::parts_universe::Universe;
use super::super::quote::{Quoting, cpu, cycle_grade, cycle_rank, cycle_rate, cycle_scan};
use super::graph_read;
use super::listen::Pools;
use super::universe_first_pick as first;

/// Пулы и токены отобранных кругов на графе котировки `q`. Ошибки: NotConfigured (пределы, базовые), узел (decimals).
pub async fn pick(q: &Quoting) -> GatewayResult<(HashSet<PoolRef>, HashSet<Address>)> {
    let ctx = &q.ctx;
    let (max_len, max_cycles) = cycle_scan::limits(ctx)?;
    let cap = cycle_scan::rank_cap(ctx);
    let usdt = q.tokens.usdt(ctx)?;
    let usdt_dec = q.tokens.decimals(ctx, usdt).await?;
    // Решение 579, этап 3 (A2): базы отбора — касса ∪ резервы кредиторов ∪ dex_dex.base_tokens (bases_liquid.rs).
    let bases = super::super::quote::bases_liquid::selection(ctx, super::super::place_cash::of(ctx.place.id).held().into_keys());
    let (g, _) = graph_read::graph_for(ctx, &q.reg, &q.tokens, usdt_dec)?;
    let mut rates = cycle_rate::Rates::new_split(&g, &q.reg); // Этап 5: стороны peer-пулов — из книги рынка.
    let mut paths = Vec::new();
    // Решение 606 (606-1): базы, у которых часть мест заняли круги с плохой стороной, — ещё и max_cycles лучших НЕ плохих:
    // иначе годный круг ниже них не проверялся бы никогда. Плохие остаются: без перепроверки они не исправятся.
    let mut short = Vec::new();
    for base in bases {
        let top = cycle_rank::top(ctx, &g, &mut rates, base, max_len, max_cycles, cap).paths;
        if top.iter().any(|p| cycle_grade::refused(ctx, &q.checks, p)) {
            short.push(base);
        }
        paths.extend(top);
    }
    let mut rates = rates.refusing(q.checks.clone());
    for base in short {
        paths.extend(cycle_rank::top(ctx, &g, &mut rates, base, max_len, max_cycles, cap).paths);
    }
    let (mut pools, mut tokens) = (HashSet::new(), HashSet::new());
    for s in paths.into_iter().flat_map(|p| p.steps) {
        pools.insert(s.edge.entry.pool.reference.clone());
        tokens.extend([s.token_in, s.token_out]);
    }
    Ok((pools, tokens))
}

/// Задача отбора (см. шапку). Принимает: состояние адаптера, вселенную, Pools вселенной (налоги монет), пробуждение
/// (universe_kick.rs), своя ли голова. Работает до отмены (задача налогов — вместе с ней). Ошибок нет.
pub async fn run(p: Parts, u: Universe, env: Pools, wake: Arc<Notify>, own: bool) {
    let mut told: Option<String> = None;
    let mut known: (HashSet<PoolRef>, HashSet<Address>) = Default::default();
    let mut taxes = Taxes(None);
    // Решение 635: в стартовой фазе сеанса отбор повторяется раньше периода (universe_first_pick.rs).
    let (mut phase, mut now) = (first::Phase::default(), false);
    loop {
        if !now {
            wake.notified().await;
        }
        now = false;
        if first::nothing(&u) {
            continue; // пулов нет — ждём следующего события, а не весь период
        }
        let was = first::own(&u);
        let q = p.quoting_of(&u, own);
        let ctx = q.ctx.clone();
        let work = Box::pin(async move { pick(&q).await });
        let got = scope(Urgency::Background, cpu::run(&ctx, work)).await;
        let failed = got.is_err();
        match got {
            Ok((mut pools, mut tokens)) => {
                told = None;
                // Этап 5 (решение 564): + пулы и токены ждущих кругов «проверка» (quote/cycle_wait.rs subjects, S0w).
                let (wp, wt) = u.scan.lock().await.subjects();
                pools.extend(wp);
                tokens.extend(wt);
                let fresh: Vec<Address> = tokens.difference(&known.1).copied().collect();
                let more = pools.difference(&known.0).next().is_some();
                u.selected.set(pools.clone(), tokens.clone());
                // Налоги монет: цикл налогов берёт список монет при старте (tax_cycle.rs) — новые токены отбора —
                // новый цикл с полным списком (известные итоги монет сохраняются, как при пересподписке рынка).
                if !fresh.is_empty() {
                    taxes.restart(&env, &u, &tokens).await;
                }
                if !fresh.is_empty() || more {
                    u.wake.coins_later(&tokens.iter().copied().collect::<Vec<_>>());
                }
                known = (pools, tokens);
            }
            Err(e) if told.as_deref() != Some(e.message.as_str()) => {
                let msg = format!("вселенная DEX ↔ DEX: отбор кругов для проверок не выполнен: {}", e.message);
                ctx.log(Level::Warn, super::universe::KIND, msg, None).await;
                told = Some(e.message);
            }
            Err(_) => {}
        }
        let pause = ctx.int("dex.quoter_check_s").unwrap_or(1).max(1);
        now = phase.next(&u, &env, was, failed, Duration::from_secs(pause)).await;
    }
}

/// Решение 615 (583-М12): отмена прежнего цикла налогов и ожидание его конца. abort снимает задачу только на её ближайшем
/// ожидании: до него она ещё может взять заявку очереди (check/recheck.rs take_taxes), и новый цикл, уже вернувший
/// недоделанное прежнего (restore), её бы не увидел. Принимает: задачу. Ошибок нет.
pub async fn stop(h: tokio::task::JoinHandle<()>) {
    h.abort();
    let _ = h.await;
}

/// Задача цикла налогов монет вселенной; снимается при замене и вместе с задачей отбора.
struct Taxes(Option<tokio::task::JoinHandle<()>>);

impl Taxes {
    /// Новый цикл налогов на монеты `tokens` (тикер — адрес); прежний к этому времени кончился (stop). Без расчётной
    /// монеты вселенной — не запускается. Ошибок нет.
    async fn restart(&mut self, pools: &Pools, u: &Universe, tokens: &HashSet<Address>) {
        if let Some(h) = self.0.take() {
            stop(h).await;
        }
        let Ok(usdt) = pools.tokens.usdt(&pools.ctx) else {
            return;
        };
        let coins = tokens.iter().filter(|t| **t != usdt).map(|t| (*t, format!("{t:#x}"))).collect();
        let job = tax_cycle::taxes(pools.clone(), coins, usdt, (u.wake.taxes.clone(), u.wake.pass.clone()));
        self.0 = Some(tokio::spawn(scope(Urgency::Check, job)));
    }
}

impl Drop for Taxes {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            h.abort();
        }
    }
}
