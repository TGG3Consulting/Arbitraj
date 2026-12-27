//! Файл: venues/bsc_dex/pools/asleep_lap.rs
//! Что делает: решение 694 — спящий пул рынка «биржа ↔ DEX» не спит без срока. Будило его только добавление ликвидности: пул, чья
//! цена вернулась к ликвидности обменом, кому сняли паузу или пополнили DODO DPP, не просыпался до переподключения пачки.
//! - look — пулы, которые пачка и так прочитала на этом блоке целиком (per_block.rs): вердикт глубины по памяти сразу после чтения;
//! - run — круг по остальным, в том числе по Liquidity Book (каждым блоком у него читается не всё, lb_head.rs) и iZiSwap с пустой
//!   лесенкой (izi_idle.rs): раз в срок лёгкое чтение (asleep_read.rs) и сравнение с памятью. Состояние сменилось или вердикт по
//!   памяти уже «глубокий» — пул назван; недостоверный назван без сравнения: его состояние вернёт только чтение.
//!
//! Обе только называют пулы (universe_risen.rs). Читает, решает и пишет в реестр одна сессия пачки (depth_review.rs run) — на
//! блоке не старее известного. Глубину не посчитать (пропал курс) — пул не назван.
//! Темп: порции по dex.load_batch / 2 пулов распределены ровно по сроку, круг не короче его; одна порция за раз, место в очереди
//! узла — как у сверки с квотером (pace.rs verify_class). Непрочитанное ждёт следующего круга. Итог круга — строка журнала (asleep_tally.rs).
//!
//! Кто вызывает: pools/market.rs (run), pools/session.rs (look), pools/depth_facts.rs (off). Вселенной не касается: у неё свой круг
//! (universe_asleep.rs). От чего зависит: pools/{asleep_read, asleep_tally, depth, universe_risen, per_block, pool_fail}.rs, node/{heads, pace}.rs.
//! Настройки: dex.asleep_recheck_s [площадка DEX] — не задана: круга нет, причина — в журнале и у спящего пула на экране «Монеты».

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::{Instant, sleep_until};

use crate::core::types::PoolRef;
use crate::gateway::urgency::scope;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::pace;
use super::super::quote::emptiness;
use super::admit::Members;
use super::asleep_tally::Tally;
use super::listen::Pools;
use super::load_batch::{Miss, batch};
use super::registry::Entry;
use super::{asleep_read, depth, per_block, pool_fail};

/// Срок круга, секунды.
pub const EVERY: &str = "dex.asleep_recheck_s";
/// Источник событий пулов: при receipts пулы не спят (depth.rs).
const SOURCE: &str = "bsc.pool_events_source";

/// Срок круга. None — не задан. Ошибок нет.
fn every(ctx: &Ctx) -> Option<Duration> {
    ctx.int(EVERY).ok().filter(|n| *n > 0).map(Duration::from_secs)
}

/// Почему спящий пул рынка никто не перепроверяет. None — перепроверяет круг. Ошибок нет.
pub fn off(ctx: &Ctx) -> Option<String> {
    (!ctx.universe && every(ctx).is_none()).then(|| {
        format!(
            "перепроверка спящих не работает: не задана {EVERY} — пул разбудит только добавление ликвидности, смена настроек глубины \
             или переподключение"
        )
    })
}

/// После чтения каждым блоком: спящие, чьё состояние прочитано на блоке `at` и уже глубокое, — на пробуждение. Узел не
/// спрашивает. Принимает: окружение, пачку, блок. Ошибок нет.
pub async fn look(p: &Pools, m: &Members, at: u64) {
    if p.ctx.universe {
        return;
    }
    let mut up = Vec::new();
    for (i, (f, _)) in m.pools.iter().enumerate() {
        let r = &f.reference;
        if m.deep.get(i).copied().unwrap_or(true) || !per_block::needs(f.family) {
            continue;
        }
        let read = p.reg.entry(r).is_some_and(|e| e.valid && e.asleep && e.synced_block == at);
        if read && depth::judge(p, r).await == Ok(true) {
            up.push(r.clone());
        }
    }
    let risen = p.reg.depth().held().risen();
    risen.add(up);
    risen.announce();
}

/// Круги один за другим (см. шапку); смена срока начинает круг заново. Не кончается; ошибок нет.
pub async fn run(p: Pools) {
    // Сколько кругов подряд пул не читается.
    let mut missed: HashMap<PoolRef, u32> = HashMap::new();
    loop {
        // Подписка — до чтения срока.
        let mut w = p.ctx.watch(vec![EVERY.into(), SOURCE.into()]);
        let work = async {
            match every(&p.ctx) {
                Some(t) => round(&p, t, &mut missed).await,
                None => {
                    if let Some(why) = off(&p.ctx).filter(|_| p.ctx.text(SOURCE).ok().as_deref() != Some("receipts")) {
                        p.signals.once(&p.ctx, Level::Warn, "dex.pool", format!("Спящие пулы рынка: {why}")).await;
                    }
                    std::future::pending().await
                }
            }
        };
        tokio::select! {
            _ = work => {}
            c = w.next() => if c.is_none() {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// Один круг. Ошибок нет: непрочитанное — в итоге круга.
async fn round(p: &Pools, every: Duration, missed: &mut HashMap<PoolRef, u32>) {
    let from = Instant::now();
    let start = p.heads.latest().map_or(0, |h| h.number);
    let mut list: Vec<PoolRef> = {
        let mut l = p.reg.matching(|e| e.asleep);
        // Пулы одного вида и менеджера — подряд: у них общие пачки, и порция не поднимает много пачек сразу.
        l.sort_by_key(|e| (e.family.id, e.pool.reference.address()));
        l.iter().map(|e| e.pool.reference.clone()).collect()
    };
    let risen = p.reg.depth().held().risen().clone();
    let asleep = list.iter().cloned().collect();
    risen.turn(&asleep);
    missed.retain(|r, _| asleep.contains(r));
    let before = risen.woken();
    let (total, mut t) = (list.len(), Tally::default());
    let step = batch(&p.ctx).map_or(total, |n| n / 2).max(1);
    while !list.is_empty() {
        let part: Vec<PoolRef> = list.drain(..step.min(list.len())).collect();
        // Сначала ожидание: к первой порции читаемые каждым блоком уже прочитаны без круга.
        sleep_until(from + every.mul_f64((total - list.len()) as f64 / total as f64)).await;
        portion(p, &part, start, &mut t, missed).await;
        risen.announce();
    }
    if total > 0 {
        t.report(p, (total, from.elapsed().as_secs(), every.as_secs()), risen.woken() - before, missed).await;
    }
    sleep_until(from + every).await;
}

/// Порция круга, начатого на блоке `start`: пул, прочитанный с тех пор, перепроверен и без него. Ошибок нет.
async fn portion(p: &Pools, part: &[PoolRef], start: u64, t: &mut Tally, missed: &mut HashMap<PoolRef, u32>) {
    let (mut named, mut ask): (Vec<PoolRef>, Vec<Arc<Entry>>) = Default::default();
    for e in part.iter().filter_map(|r| p.reg.entry(r)).filter(|e| e.asleep) {
        if !e.valid {
            t.invalid += 1;
            if !pool_fail::paused(p, &e.pool.reference) {
                named.push(e.pool.reference.clone());
            }
        } else if e.synced_block > start {
            t.fresh += 1;
        } else {
            ask.push(e);
        }
    }
    let got: Vec<Result<bool, Miss>> = match p.heads.fresh(&p.ctx) {
        Ok(h) => scope(pace::verify_class(&p.ctx), asleep_read::changed(p, &ask, h.number)).await,
        Err(e) => ask.iter().map(|_| Err(e.clone())).collect(),
    };
    for (e, got) in ask.iter().zip(got) {
        let r = &e.pool.reference;
        let moved = match got {
            Ok(x) => x,
            Err(why) => {
                t.failed += 1;
                t.why.get_or_insert(why.message);
                *missed.entry(r.clone()).or_default() += 1;
                continue;
            }
        };
        missed.remove(r);
        t.read += 1;
        t.moved += usize::from(moved);
        // Вердикты порции считаются подряд, без ожиданий — между ними уступаем остальным задачам.
        tokio::task::yield_now().await;
        let deep = depth::judge(p, r).await;
        let kind = match (&deep, emptiness::empty(e)) {
            (Err(_), _) => &mut t.no_rate,
            (_, true) => &mut t.empty,
            _ => &mut t.small,
        };
        *kind += 1;
        if deep.is_ok_and(|deep| deep || moved) {
            named.push(r.clone());
        }
    }
    t.named += named.len();
    p.reg.depth().held().risen().add(named);
}
