//! Файл: venues/bsc_dex/pools/universe_select_wait.rs
//! Что делает: решение 639 (639-2) — что из вселенной проверять сейчас, поверх отбора (pools/universe_select.rs):
//! - tell — проход кругов закончился: есть круг, ждущий проверки (quote/cycle_wait.rs subjects: налоги, сверка, крючок,
//!   проба), чьих пулов или токенов в отборе нет, — будит задачу отбора. Тот же ждущий набор второй раз не будит: он уже в
//!   отборе;
//! - Chosen::until — задача отбора ждёт своего периода (dex.quoter_check_s), но такой круг берёт на проверку раньше: сразу,
//!   если с прошлого отбора прошло dex.verify_retry_s, иначе — когда пройдёт. Раньше он ждал следующего отбора, до
//!   dex.quoter_check_s, а расхождение живёт секунды. Не задана dex.verify_retry_s — только период;
//! - Chosen::add — к набору добавляются только новые пулы и токены, полного отбора нет. Сверку, крючки и пробы новых пулов
//!   запускает «пул готов» (циклы берут не пройденные ими — check/fresh.rs). Налоги — монеты, которых ещё нет в итогах, и
//!   монеты новых пулов — вторым циклом (639-3, check/tax_extra.rs); основной, по всему отбору, добавка не трогает, список
//!   ему обновит следующий отбор. Встречный токен нового пула заново не проверяется: проба меряет налог монеты пула;
//! - proceeds — пулы «база → dex_dex.proceeds_token»: обмен выручки не должен ждать, пока такой пул попадёт в круг.
//!
//! Второй раз круг не ждёт: итоги проверок (check/state.rs) при выходе пула из отбора не стираются, а пройденный пул циклы
//! помнят (Fresh.seen).
//! Нагрузка: добавлений — не больше одного за dex.verify_retry_s; вызовов к узлу — не больше темпа очереди служб
//! dex_dex.universe_rps, что бы ни нашлось. Числом пулов добавка не ограничена: налоги монеты проверяются по всем её пулам.
//! Кто вызывает: pools/universe_select.rs, venue_scan.rs (tell).
//! От чего зависит: parts_universe.rs, pools/{only, listen, graph}.rs, check/{recheck, state, tax_extra}.rs, quote/bases_liquid.rs.
//! Настройки: dex.verify_retry_s, dex_dex.proceeds_token [площадка DEX].

use std::collections::HashSet;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use alloy_primitives::Address;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::core::types::PoolRef;

use super::super::check::tax_extra::Extra;
use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::super::quote::bases_liquid::proceeds_token;
use super::graph::Graph;
use super::listen::Pools;
use super::universe_select::Taxes;

/// Пулы и токены ждущих кругов.
type Subjects = (HashSet<PoolRef>, HashSet<Address>);

/// Ждущие круги последнего прохода и звонок отбору. Служба читает отсюда, а не из памяти кругов (Universe.scan): тот замок
/// отдаётся по очереди, и служба, чьи потоки заняты, держала бы следующий проход (решение 640-1).
#[derive(Default)]
pub struct Waits {
    bell: Notify,
    last: Mutex<Subjects>,
}

impl Waits {
    /// Ждущие круги последнего прохода. Ошибок нет.
    pub fn subjects(&self) -> Subjects {
        self.last.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Проход кончился: ждущие круги — службе; есть вне отбора — разбудить отбор (см. шапку). Ошибок нет.
pub async fn tell(u: &Universe) {
    let (pools, tokens) = u.scan.lock().await.subjects();
    // Сначала список, потом сверка: набор, поставленный между ними, увидит список сам (until) или не пройдёт сверку здесь.
    *u.waits.last.lock().unwrap_or_else(|p| p.into_inner()) = (pools.clone(), tokens.clone());
    if !u.selected.holds(&pools, &tokens) {
        u.waits.bell.notify_one();
    }
}

/// Пулы графа «база — валюта выручки» и их токены (см. шапку). Ошибок нет.
pub fn proceeds(ctx: &Ctx, g: &Graph, bases: &[Address]) -> (HashSet<PoolRef>, HashSet<Address>) {
    let (mut pools, mut tokens) = (HashSet::new(), HashSet::new());
    let Some(cur) = proceeds_token(ctx) else { return (pools, tokens) };
    for base in bases.iter().filter(|b| **b != cur) {
        for e in g.edge_ids(*base).iter().map(|&i| g.edge(i)).filter(|e| e.other(*base) == cur) {
            pools.insert(e.entry.pool.reference.clone());
            tokens.extend([*base, cur]);
        }
    }
    (pools, tokens)
}

/// Набор отбора в силе и циклы налогов: основной — по всему отбору, второй — по добавкам.
#[derive(Default)]
pub struct Chosen {
    pools: HashSet<PoolRef>,
    tokens: HashSet<Address>,
    taxes: Taxes,
    /// Монеты, с которыми запущен основной цикл.
    main: HashSet<Address>,
    extra: Extra,
}

impl Chosen {
    /// Полный отбор: набор заменяется. Принимает: Pools вселенной, вселенную, пулы и токены. Ошибок нет.
    pub(super) async fn replace(&mut self, env: &Pools, u: &Universe, pools: HashSet<PoolRef>, tokens: HashSet<Address>) {
        let fresh = tokens.difference(&self.tokens).next().is_some();
        let more = pools.difference(&self.pools).next().is_some();
        u.selected.set(pools.clone(), tokens.clone());
        // Налоги монет: цикл налогов берёт список монет при старте (tax_cycle.rs) — новые токены отбора —
        // новый цикл с полным списком (известные итоги монет сохраняются, как при пересподписке рынка).
        if tokens.difference(&self.main).next().is_some() {
            self.taxes.restart(env, u, &tokens).await;
            self.main.clone_from(&tokens);
            self.extra.handed();
        }
        if fresh || more {
            u.wake.coins_later(&tokens.iter().copied().collect::<Vec<_>>());
        }
        (self.pools, self.tokens) = (pools, tokens);
    }

    /// Ждущие круги прохода — к набору (см. шапку). Возвращает: true — добавлено. Ошибок нет.
    fn add(&mut self, env: &Pools, u: &Universe) -> bool {
        let (pools, tokens) = u.waits.subjects();
        let pools: Vec<PoolRef> = pools.difference(&self.pools).cloned().collect();
        let tokens: Vec<Address> = tokens.difference(&self.tokens).copied().collect();
        if pools.is_empty() && tokens.is_empty() {
            return false;
        }
        let checked = |t: &Address| env.checks.coin(t).and_then(|c| c.checked_at);
        let own = pools.iter().filter(|r| !env.reg.is_peer(r)).filter_map(|r| env.reg.entry(r)); // пулы рынка пробует рынок
        let need: HashSet<Address> = tokens.iter().copied().filter(|t| checked(t).is_none()).chain(own.map(|e| e.coin)).collect();
        self.pools.extend(pools);
        self.tokens.extend(tokens);
        self.tokens.extend(need.iter().copied());
        u.selected.set(self.pools.clone(), self.tokens.clone());
        self.extra.add(env, &u.wake.pass, need);
        env.signals.pool_ready();
        true
    }

    /// Ждёт следующего отбора `next`; ждущие круги берёт на проверку раньше (см. шапку). Возвращает: итог `next`. Ошибок нет.
    pub async fn until(&mut self, env: &Pools, u: &Universe, next: impl Future<Output = bool>) -> bool {
        tokio::pin!(next);
        // Круг, о котором tell сверился ещё с прежним набором и не позвонил (набор меняли в этот момент), ждал бы лишний проход (640-б).
        self.add(env, u);
        let mut last = Instant::now();
        loop {
            let gap = env.ctx.int("dex.verify_retry_s").ok().filter(|s| *s > 0).map(Duration::from_secs);
            let told = async {
                u.waits.bell.notified().await;
                match gap {
                    Some(g) => tokio::time::sleep_until(last + g).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                n = &mut next => return n,
                () = told => if self.add(env, u) {
                    last = Instant::now();
                },
            }
        }
    }
}
