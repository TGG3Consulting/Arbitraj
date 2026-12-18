//! Файл: venues/bsc_dex/node/receipts_index.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд «Перепроверка 2б» (б), review-2b Б2) — раздача блока ПОСЛЕДОВАТЕЛЮ
//! вселенной (node/receipts_follow.rs), уступающая рынку и дешёвая при тысячах подписок вселенной:
//! - индекс «адрес → номера логов блока» строится одним проходом; подписке с адресами (пачки пулов, наблюдатель
//!   созданий) проверяются только логи её адресов, без адреса — все (как Feed::deliver); порядок логов — прежний;
//! - подписки — кусками по CHUNK под коротким замком своей ленты; перед каждым куском — ожидание, пока счётчик
//!   подтверждений рыночной ленты (log_rx.rs Unread: +1 на время Feed::deliver рынка в deliver_then_follow и
//!   незабранные читателями рынка логи) не станет нулём (С-2б-3 п. 1): разбор вселенной не идёт, пока рынок раздаёт
//!   блок и его читатели не забрали логи;
//! - подписки, появившиеся за время раздачи, получают логи блока и номер блока ставится под ОДНИМ замком в конце (как
//!   Feed::deliver: подписка после раздачи видит номер ≥ блока — логи не теряются).
//!
//! Кто вызывает: node/receipts_idle.rs (поток последователя SCHED_IDLE с местом яруса Background).
//! От чего зависит: receipts.rs (Feed, State), log_filter.rs (Filter::addresses, matches), log_rx.rs (send, счёт).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::receipts::{Feed, State};

/// Подписок в куске раздачи последователя.
const CHUNK: usize = 8;
/// Шаг ожидания подтверждений рынка (поток последователя спит, CPU не занимает).
const WAIT: Duration = Duration::from_micros(50);

/// Индекс «адрес → номера логов» блока. Ошибок нет.
type Index = HashMap<String, Vec<usize>>;

impl Feed {
    /// Ждёт, пока счётчик подтверждений рыночной ленты `market` — ноль (сон шагами WAIT). Ошибок нет.
    pub(super) fn wait_taken(market: &AtomicUsize) {
        while market.load(Ordering::Acquire) != 0 {
            std::thread::sleep(WAIT);
        }
    }

    /// Раздача блока последователю (см. шапку). Принимает: логи, номер блока, счётчик подтверждений рынка. Ошибок нет.
    pub(super) fn deliver_indexed(&self, logs: &[Value], last: u64, market: &AtomicUsize) {
        let mut by: Index = HashMap::new();
        for (i, l) in logs.iter().enumerate() {
            if let Some(a) = l.get("address").and_then(Value::as_str) {
                by.entry(a.to_ascii_lowercase()).or_default().push(i);
            }
        }
        let ids: Vec<String> = self.lock().subs.keys().cloned().collect();
        for part in ids.chunks(CHUNK) {
            Feed::wait_taken(market);
            send_to(&mut self.lock(), part, logs, &by, &self.inner.follow.unread);
        }
        let mut s = self.lock();
        let seen: HashSet<&String> = ids.iter().collect();
        let fresh: Vec<String> = s.subs.keys().filter(|k| !seen.contains(k)).cloned().collect();
        send_to(&mut s, &fresh, logs, &by, &self.inner.follow.unread);
        self.inner.last.send_replace(Some(last));
    }
}

/// Логи блока подпискам `ids` со счётом своей ленты `unread` (снятые приёмники — долой). Ошибок нет.
fn send_to(s: &mut State, ids: &[String], logs: &[Value], by: &Index, unread: &AtomicUsize) {
    let mut gone = Vec::new();
    for id in ids {
        let Some((f, tx)) = s.subs.get(id) else {
            continue;
        };
        let mut idx: Vec<usize> = match f.addresses() {
            Some(a) => a.iter().filter_map(|x| by.get(x)).flatten().copied().filter(|i| f.matches(&logs[*i])).collect(),
            None => (0..logs.len()).filter(|i| f.matches(&logs[*i])).collect(),
        };
        idx.sort_unstable();
        if !super::log_rx::send(tx, &idx, logs, unread) {
            gone.push(id.clone());
        }
    }
    for id in gone {
        s.subs.remove(&id);
    }
}
