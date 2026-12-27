//! Файл: venues/bsc_dex/pools/universe_rekind.rs
//! Что делает: решение 707 (Н1) — вид DEX сменился на ходу (dex.kind; модуль EtherVista или Ring размещён; kyber_elastic →
//! kyber_elastic_v5): пулы этой DEX во вселенной несут прежний вид, и pools/dex_rules.rs still их не котирует. Переподключаются
//! только пулы этой DEX: её пачки слушателей гасятся (группа — вид, с которым пачки подключены), записи, ожидание чтения и итоги проб
//! прежнего вида снимаются, пулы из uni_on подключаются заново настоящей проверкой нового вида. Остальные DEX не трогаются.
//! DEX выключена или ей не хватает настройки — ничего: вид сравнивается, когда она снова подключена. Не вышло (база, пачка не
//! погасла) — ошибка: сеанс пересобирается целиком, это десятки минут, причина — в журнал.
//! Кто вызывает: pools/universe_live.rs (изменение настройки области DEX), pools/universe_attach.rs (note).
//! От чего зависит: pools/{universe_attach, universe_store, families, registry, loading, attach}.rs, check/state.rs.
//! Настройки: своих нет; вид — через families::classify.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::task::AbortHandle;

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::super::check::state::PoolFacts;
use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::families::{self, Family};
use super::listen::Pools;
use super::universe::KIND;
use super::universe_attach::{self as att, Sink};
use super::universe_live;
use super::universe_store::{self as store, UniPool};

/// Пачки слушателей, подключённые с одним видом DEX.
pub struct Group {
    family: &'static Family,
    tasks: Vec<AbortHandle>,
}

/// Группы сеанса.
pub type Groups = Arc<Mutex<Vec<Group>>>;

/// Сколько ждать остановки погашенных пачек: шагов по 10 мс.
const STOP_STEPS: u32 = 1000;

/// Пулы вида `family` подключены; новые задачи — sink.tasks с номера `from`. Ошибок нет.
pub(super) fn note(sink: &Sink, family: &'static Family, from: usize) {
    let tasks: Vec<AbortHandle> =
        sink.tasks.lock().unwrap_or_else(PoisonError::into_inner).iter().skip(from).map(|t| t.abort_handle()).collect();
    let mut groups = sink.groups.lock().unwrap_or_else(PoisonError::into_inner);
    match groups.iter_mut().find(|g| std::ptr::eq(g.family, family)) {
        Some(g) => g.tasks.extend(tasks),
        None => groups.push(Group { family, tasks }),
    }
}

/// DEX сеанса, чей вид теперь другой (подключённые: у прочих вид не известен). Ошибок нет.
pub fn changed(ctx: &Ctx, sink: &Sink) -> BTreeSet<&'static str> {
    let had: Vec<&'static Family> =
        sink.groups.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|g| g.family).collect();
    had.into_iter()
        .filter(|f| families::classify(ctx, f.id).is_ok_and(|now| !std::ptr::eq(now, *f)))
        .map(|f| f.id)
        .collect()
}

/// Снимает пулы DEX `id` (см. шапку): `list` — её пулы вселенной. Возвращает: false — пачка не погасла за срок. Ошибок нет.
async fn detach(pools: &Pools, u: &Universe, sink: &Sink, id: &str, list: &[UniPool]) -> bool {
    let tasks: Vec<AbortHandle> = {
        let mut groups = sink.groups.lock().unwrap_or_else(PoisonError::into_inner);
        let (mine, rest): (Vec<Group>, Vec<Group>) = groups.drain(..).partition(|g| g.family.id == id);
        *groups = rest;
        mine.into_iter().flat_map(|g| g.tasks).collect()
    };
    tasks.iter().for_each(AbortHandle::abort);
    // Ключ открытой пачки — «вид:менеджер» (batches.rs by_family): новые пулы пойдут в новую пачку.
    let mine = format!("{id}:");
    sink.late.lock().unwrap_or_else(PoisonError::into_inner).retain(|k, _| !k.starts_with(&mine));
    let mut steps = 0;
    while !tasks.iter().all(AbortHandle::is_finished) {
        if steps == STOP_STEPS {
            return false;
        }
        steps += 1;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sink.tasks.lock().unwrap_or_else(PoisonError::into_inner).retain(|t| !t.is_finished());
    let read: Vec<PoolRef> =
        u.reg.snapshot().iter().filter(|e| e.family.id == id).map(|e| e.pool.reference.clone()).collect();
    u.reg.retain(|e| e.family.id != id);
    // Пробы прежнего вида шли другим путём (роутер, а не модуль): газ, налоги и сверка — заново.
    read.iter().for_each(|r| u.checks.update_pool(r, |f| *f = PoolFacts::default()));
    let gone: HashSet<PoolRef> = list.iter().map(|x| att::reference(&pools.ctx, x)).chain(read).collect();
    gone.iter().for_each(|r| pools.loading.done(r));
    sink.known.lock().unwrap_or_else(PoisonError::into_inner).retain(|r| !gone.contains(r));
    true
}

/// Переподключает пулы DEX, чей вид сменился. Возвращает: пулы, не подключённые из-за узла (повтор — в конце прохода).
/// Ошибки (текст): переподключить не вышло — сеанс пересобирается целиком.
pub async fn run(pools: &Pools, u: &Universe, sink: &Sink) -> Result<Vec<UniPool>, String> {
    let mut left = Vec::new();
    for id in changed(&pools.ctx, sink) {
        let whole = |why: String| {
            format!("вселенная DEX ↔ DEX: у DEX {id} сменился вид, переподключить только её пулы не вышло ({why}) — сеанс пересобирается целиком, это десятки минут")
        };
        let list = store::on_pools(&pools.ctx, id).await.map_err(|e| whole(e.message))?;
        if !detach(pools, u, sink, id, &list).await {
            return Err(whole("прежние слушатели не остановились".into()));
        }
        let failed = universe_live::restore(pools, u, sink, list.clone()).await;
        let text = format!("вселенная DEX ↔ DEX: у DEX {id} сменился вид — переподключены только её пулы: {} из {}", list.len() - failed.len(), list.len());
        pools.ctx.log(Level::Info, KIND, text, None).await;
        left.extend(failed);
    }
    Ok(left)
}
