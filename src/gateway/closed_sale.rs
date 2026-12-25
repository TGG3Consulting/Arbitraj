//! Файл: gateway/closed_sale.rs
//! Что делает: решение 670 — ход закрытой продажи монеты в Ethereum, общий для адаптера и ядра. На сделку:
//! - сколько попыток подряд не вошло, с какого времени и блока, и когда об этом сказано человеку;
//! - почему адаптер вернул продажу (hand / take): нет готового строителя, не вошла несколько раз подряд. Код ошибки — QueueHalted
//!   («не подписано, ждать»): он не тратит повторы stuck.unsent_retries_max. Отличает её от остановленной очереди запись здесь;
//! - идёт ли продажа закрытым путём сейчас (start) и просит ли человек её забрать (ask). Просьба исполняется, только когда ни одной
//!   попытки в полёте нет: адаптер перестаёт слать и возвращает продажу, ядро отдаёт монету (core/closed_wait.rs);
//! - прежние попытки (Past): после перестройки цепи любая могла войти — по ним её засчитывают (closed/sale.rs, core/closed_late.rs).
//!
//! Память процесса. После перезапуска прежние попытки возвращает closed/watch.rs resume, а ждала ли сделка строителя — в её учёте
//! (Deal.builder_wait). Кто вызывает: venues/bsc_dex/closed/{path, sale, signed, watch}.rs, core/{queue_wait, closed_wait, closed_late,
//! closed_take}.rs. От чего зависит: core/types, gateway/pending.rs. Настроек нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alloy_primitives::B256;

use super::pending::PendingRef;
use crate::core::types::TradeRequest;

/// Почему продажа вернулась ядру.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Нет ни одного готового строителя: ждать его.
    NoBuilder,
    /// Не вошла несколько блоков подряд или её просит человек: новая котировка и правила сделки.
    Missed,
}

/// Счёт невходов: попыток, секунд и блоков с первой.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub tries: u32,
    pub secs: u64,
    pub blocks: u64,
}

/// Невошедшая попытка: чем её найти, если блок перестроят.
#[derive(Debug, Clone)]
pub struct Past {
    pub hash: B256,
    pub nonce: u64,
    pub req: TradeRequest,
    pub pend: PendingRef,
}

struct Row {
    /// Последнее обращение: давно забытая запись убирается.
    seen: Instant,
    began: Instant,
    block: u64,
    tries: u32,
    blocks: u64,
    /// На каком числе блоков человеку сказано последний раз.
    told: u64,
    why: Option<Why>,
    active: bool,
    ask: Option<String>,
    past: Vec<Past>,
}

/// Без обращений дольше — запись забытой сделки, при следующей записи убирается.
const KEEP: Duration = Duration::from_secs(86_400);

static ROWS: LazyLock<Mutex<HashMap<String, Row>>> = LazyLock::new(Default::default);

fn rows() -> MutexGuard<'static, HashMap<String, Row>> {
    ROWS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Меняет запись сделки (нет — новая).
fn with<T>(deal: &str, change: impl FnOnce(&mut Row) -> T) -> T {
    let mut m = rows();
    m.retain(|_, r| r.seen.elapsed() < KEEP);
    let r = m.entry(deal.into()).or_insert_with(|| Row {
        seen: Instant::now(),
        began: Instant::now(),
        block: 0,
        tries: 0,
        blocks: 0,
        told: 0,
        why: None,
        active: false,
        ask: None,
        past: Vec::new(),
    });
    r.seen = Instant::now();
    change(r)
}

/// Попытка продажи сделки не вошла. Принимает: сделку, блок попытки, текущий блок. Возвращает: счёт с первой попытки. Ошибок нет.
pub fn missed(deal: &str, block: u64, head: u64) -> Count {
    with(deal, |r| {
        if r.tries == 0 {
            (r.began, r.block) = (Instant::now(), block);
        }
        r.tries += 1;
        r.blocks = head.saturating_sub(r.block);
        Count { tries: r.tries, secs: r.began.elapsed().as_secs(), blocks: r.blocks }
    })
}

/// Пора ли сказать человеку о невходах: прошло ещё `every` блоков. Возвращает: счёт; None — рано или невходов нет. Ошибок нет.
pub fn due(deal: &str, every: u64) -> Option<Count> {
    let mut m = rows();
    let r = m.get_mut(deal).filter(|r| r.blocks / every.max(1) > r.told / every.max(1))?;
    r.told = r.blocks;
    Some(Count { tries: r.tries, secs: r.began.elapsed().as_secs(), blocks: r.blocks })
}

/// Продажа возвращается ядру с причиной `why`. Ошибок нет.
pub fn hand(deal: &str, why: Why) {
    with(deal, |r| r.why = Some(why));
}

/// Почему адаптер вернул продажу; отметка снимается, счёт остаётся. None — остановлена очередь кошелька. Ошибок нет.
pub fn take(deal: &str) -> Option<Why> {
    rows().get_mut(deal).and_then(|r| r.why.take())
}

/// Продажа ещё ждёт: запись не забывать. Ошибок нет.
pub fn touch(deal: &str) {
    with(deal, |_| ());
}

/// Продажа вошла — записи сделки больше нет. Ошибок нет.
pub fn done(deal: &str) {
    rows().remove(deal);
}

/// Продажа идёт закрытым путём, пока жив страж: можно просить её забрать. Возвращена ядру (hand) — остаётся и после него, до idle.
pub struct Busy(String);

/// Начало продажи или ожидания. Ошибок нет.
pub fn start(deal: &str) -> Busy {
    with(deal, |r| r.active = true);
    Busy(deal.into())
}

impl Drop for Busy {
    fn drop(&mut self) {
        // Кончилась не возвратом ядру (вошла, исход неизвестен, задачу сняли) — просить больше нечего.
        if let Some(r) = rows().get_mut(&self.0).filter(|r| r.why.is_none()) {
            (r.active, r.ask) = (false, None);
        }
    }
}

/// Ядро приняло продажу: в полёте ничего нет. Возвращает: кто просил её забрать. Просьбы дальше не принимаются. Ошибок нет.
pub fn idle(deal: &str) -> Option<String> {
    let mut m = rows();
    let r = m.get_mut(deal)?;
    r.active = false;
    r.ask.take()
}

/// Человек просит забрать продажу. Возвращает: принято ли — нет, если закрытая продажа сейчас не идёт. Ошибок нет.
pub fn ask(deal: &str, who: &str) -> bool {
    let mut m = rows();
    let Some(r) = m.get_mut(deal).filter(|r| r.active) else {
        return false;
    };
    r.ask = Some(who.into());
    true
}

/// Просит ли человек забрать продажу. Ошибок нет.
pub fn asked(deal: &str) -> bool {
    rows().get(deal).is_some_and(|r| r.ask.is_some())
}

/// Запомнить невошедшую попытку. Повтор той же ничего не меняет. Ошибок нет.
pub fn remember(deal: &str, p: Past) {
    with(deal, |r| {
        if !r.past.iter().any(|x| x.hash == p.hash) {
            r.past.push(p);
        }
    });
}

/// Попытка войти уже не может: её блок окончателен. Ошибок нет.
pub fn forget(deal: &str, hash: B256) {
    if let Some(r) = rows().get_mut(deal) {
        r.past.retain(|x| x.hash != hash);
    }
}

/// Прежние попытки продажи сделки. Ошибок нет.
pub fn past(deal: &str) -> Vec<Past> {
    rows().get(deal).map(|r| r.past.clone()).unwrap_or_default()
}

#[cfg(test)]
#[path = "closed_sale_tests.rs"]
mod tests;
