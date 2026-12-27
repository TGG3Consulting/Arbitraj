//! Файл: venues/bsc_dex/pools/depth_review.rs
//! Что делает: решение 640-б — пересмотр «слушать ли пул целиком» у подключённых пулов вселенной, когда удержанный курс их встречного
//! токена появился или сменился на шаг (rate_held.rs). Раньше пул без курса считался глубоким до переподключения пачки и слушался весь.
//! - сигнал — после публикации графа на новом курсе (rate_cell.rs announce): глубина уже посчитана, пачка берёт её из книги;
//! - пачки идут по одной, в порядке прихода; ждущая разбирает события как обычно. Дождавшись, пачка смотрит таблицу на этот момент:
//!   несколько смен подряд дают ей один пересмотр;
//! - слушаемый стал мелким — засыпает. Спящий по памяти стал глубоким — перечитывается с узла и просыпается, только если чтение это
//!   подтвердило. Пул, выросший за счёт обменов во сне, по памяти не виден: его находит круг перепроверки (решение 669,
//!   universe_risen.rs) и просит перечитать тем же путём — и без курса с шагом;
//! - на пачку — одна смена подписок; состав прежний — ни одной.
//!
//! Рынок сигнала о курсе не получает никогда. Решение 694: спящих рынка называет их перепроверка (asleep_lap.rs), и у него ещё:
//! - за один пересмотр — не больше dex.load_batch / 2 пулов, остальные — следующими: пока идёт чтение, события пачки ждут;
//! - пул, чья память уже на последней голове, с узла не перечитывается: чтение дало бы тот же блок;
//! - курса нет, глубину не посчитать — пул спит дальше.
//! Кто вызывает: pools/session.rs. От чего зависит: pools/{rate_held, universe_risen, depth, depth_sync, group, admit, http_wait,
//! session_lanes, load_batch}.rs, quote/shallow_rate.rs. Настройки: dex.load_batch; через вызываемые — их.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use alloy_primitives::Address;
use tokio::sync::{OwnedMutexGuard, watch};

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayError;
use crate::storage::journal::Level;

use super::super::quote::shallow_rate;
use super::admit::Members;
use super::group::{Group, Topics};
use super::listen::{End, Pools};
use super::load_batch::batch;
use super::rate_held::Table;
use super::reload::Missing;
use super::session_lanes::EventLanes;
use super::{depth, depth_sync, http_wait, rate_held, stale_read};

/// Место в очереди пачек.
type Wait = Pin<Box<dyn Future<Output = OwnedMutexGuard<()>> + Send>>;

/// Пересмотр одной пачки: подписка на смену курса, место в очереди, поколения курса прошлого пересмотра.
pub struct Review {
    rx: watch::Receiver<u64>,
    /// Решения 669, 694: перепроверка назвала спящие пулы (universe_risen.rs).
    up: watch::Receiver<u64>,
    wait: Option<Wait>,
    seen: HashMap<Address, u64>,
}

/// Что меняется в пачке: кто засыпает и кого перечитать с узла.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub sleep: Vec<usize>,
    pub ask: Vec<usize>,
}

impl Review {
    /// Пересмотр новой пачки. Курс с шагом работает — первый пересмотр сразу: запись могла смениться, пока пачка подключалась, и этот
    /// сигнал уже прошёл. Ошибок нет.
    pub fn new(p: &Pools) -> Review {
        let mut rx = p.reg.depth().held().watch();
        if rate_held::rule(&p.ctx).is_some() {
            rx.mark_changed();
        }
        Review { rx, up: p.reg.depth().held().risen().watch(), wait: None, seen: HashMap::new() }
    }

    /// Ждёт смены курса, затем своей очереди. Отмена (сработала другая ветка пачки) места в очереди не теряет. Ошибок нет.
    pub async fn turn(&mut self, p: &Pools) -> OwnedMutexGuard<()> {
        if self.wait.is_none() {
            let open = tokio::select! {
                r = self.rx.changed() => r.is_ok(),
                r = self.up.changed() => r.is_ok(),
            };
            if !open {
                return std::future::pending().await;
            }
            self.wait = Some(Box::pin(p.reg.depth().held().turn().lock_owned()));
        }
        let Some(wait) = self.wait.as_mut() else { return std::future::pending().await };
        let one = wait.await;
        self.wait = None;
        self.rx.mark_unchanged(); // Пересмотр идёт по таблице сейчас — прежние сигналы учтены.
        self.up.mark_unchanged();
        one
    }

    /// План пересмотра (см. шапку): только пулы, у чьего встречного сменилось поколение записи. Узел не спрашивает. Ошибок нет.
    pub async fn plan(&mut self, p: &Pools, m: &Members, t: &Table) -> Plan {
        let mut plan = Plan::default();
        let mut now = HashMap::new();
        for (i, (f, _)) in m.pools.iter().enumerate() {
            let Some(e) = p.reg.entry(&f.reference) else { continue };
            let g = t.generation(&e.usdt);
            now.insert(e.usdt, g);
            if g == self.seen.get(&e.usdt).copied().unwrap_or(0) || !e.valid || stale_read::waiting(&m.missing, i) {
                continue;
            }
            let awake = m.deep.get(i).copied().unwrap_or(true);
            if !awake && g == 0 {
                continue; // Курс пропал: глубину не посчитать, будить нечем.
            }
            match (awake, depth::deep(p, &f.reference).await) {
                (true, false) => plan.sleep.push(i),
                (false, true) => plan.ask.push(i),
                _ => {}
            }
        }
        self.seen = now;
        plan
    }

    /// Пересмотр пачки (см. шапку). Ошибки: End — обрыв подписки, узел, ядро закрыло канал.
    pub async fn run(&mut self, p: &Pools, g: &mut Group, m: &mut Members, lanes: &mut EventLanes) -> Result<(), End> {
        let mut plan = match shallow_rate::table(&p.ctx, &p.reg) {
            Some(t) => self.plan(p, m, &t).await,
            None => Plan::default(),
        };
        // Решения 669, 694: спящие, которых назвала перепроверка, — перечитать с узла.
        let risen = p.reg.depth().held().risen();
        let mut money = risen.take(m.pools.iter().map(|(f, _)| &f.reference));
        money.retain(|&i| !m.deep.get(i).copied().unwrap_or(true) && !stale_read::waiting(&m.missing, i));
        let market = !p.ctx.universe;
        let per = batch(&p.ctx).map_or(usize::MAX, |n| (n / 2).max(1));
        if market && money.len() > per {
            risen.add(money.split_off(per).into_iter().map(|i| m.pools[i].0.reference.clone()));
            self.up.mark_changed();
        }
        plan.ask.extend(&money);
        plan.ask.sort_unstable();
        plan.ask.dedup();
        if plan == Plan::default() {
            return Ok(());
        }
        lanes.drain(p, m).await?; // Смена состава — после всего принятого, как при смене порога (session.rs).
        let min = p.heads.latest().map_or(0, |h| h.number);
        let (fresh, ask): (Vec<usize>, Vec<usize>) =
            plan.ask.iter().copied().partition(|&i| market && at_head(p, &m.pools[i].0.reference));
        let (failed, mut woke) = if ask.is_empty() { Default::default() } else { depth_sync::read(p, m, &ask, min).await? };
        if market {
            woke.extend(fresh);
            woke = sure(p, m, woke).await;
        }
        risen.put_off(money.iter().filter(|i| failed.contains(i)).map(|&i| m.pools[i].0.reference.clone()));
        risen.woke(money.iter().filter(|i| woke.contains(i)).count());
        if plan.sleep.is_empty() && woke.is_empty() {
            return Ok(());
        }
        for &i in &plan.sleep {
            m.deep[i] = false;
            depth::mark(p, &m.pools[i].0.reference, true);
            p.reg.depth().held().load().slept(&m.pools[i].0.reference);
        }
        let (full, thin) = (0..m.pools.len()).partition(|i| m.deep[*i] || woke.contains(i));
        g.set(&m.pools, full, Topics::Full).await.map_err(broken)?;
        g.set(&m.pools, thin, Topics::Liquidity).await.map_err(broken)?;
        p.reg.depth().held().load().resubscribed();
        if !woke.is_empty() {
            wake(p, g, m, &woke).await?;
        }
        let msg = if market {
            p.signals.pool_ready(); // Один на пересмотр: сверка с квотером берёт проснувшихся пачкой и сразу.
            format!("Перепроверка спящих: {} пул(ов) стали глубокими — снова слушаются полностью", woke.len())
        } else {
            format!("Курс встречного сменился или деньги спящего пула выросли: {} пул(ов) уснуло, {} — снова слушаются полностью", plan.sleep.len(), woke.len())
        };
        p.ctx.log(Level::Info, "dex.pool", msg, None).await;
        Ok(())
    }
}

/// Память пула — на последней голове целиком: чтение «не раньше неё» (reload_many.rs at_fresh) дало бы то же. Ошибок нет.
fn at_head(p: &Pools, r: &PoolRef) -> bool {
    let e = p.reg.entry(r).filter(|e| e.valid && e.synced_log.is_none());
    e.zip(p.heads.latest()).is_some_and(|(e, h)| e.synced_block >= h.number)
}

/// Кто из прочитанных глубок наверняка (depth.rs judge): «глубину не посчитать» здесь не будит. Ошибок нет.
async fn sure(p: &Pools, m: &Members, idx: Vec<usize>) -> Vec<usize> {
    let mut out = Vec::with_capacity(idx.len());
    for i in idx {
        if depth::judge(p, &m.pools[i].0.reference).await == Ok(true) {
            out.push(i);
        }
    }
    out
}

/// Проснувшиеся: чтение на блоке новой подписки — события после него уже в канале (как admit.rs wake). Ошибки: End.
async fn wake(p: &Pools, g: &Group, m: &mut Members, woke: &[usize]) -> Result<(), End> {
    let at = g.block().await.map_err(broken)?;
    http_wait::http_reached(p, at).await.map_err(broken)?;
    let (failed, _) = depth_sync::read(p, m, woke, at).await?;
    for &i in woke {
        let r = m.pools[i].0.reference.clone();
        m.deep[i] = true;
        depth::mark(p, &r, false);
        if failed.contains(&i) {
            depth_sync::fail(p, &[r]);
            m.missing.push(Missing { i, tries: 0 });
        }
    }
    Ok(())
}

/// Ошибка узла → конец сессии с причиной.
fn broken(e: GatewayError) -> End {
    End::Broken(e.message)
}
