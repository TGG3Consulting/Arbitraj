//! Файл: venues/bsc_dex/node/receipts_index.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд «Перепроверка 2б» (б), review-2b Б2) — раздача блока ПОСЛЕДОВАТЕЛЮ
//! вселенной (node/receipts_follow.rs), уступающая рынку и дешёвая при тысячах подписок вселенной:
//! - индекс «адрес → номера логов блока» строится одним проходом; подписке с адресами (пачки пулов, наблюдатель
//!   созданий) проверяются только логи её адресов, без адреса — все (как Feed::deliver); порядок логов — прежний;
//! - под замком своей ленты — только копия списка подписок (фильтр, отправитель), сверка и отправка — без замка
//!   (С-2б-4, П4: поток с пониженным приоритетом не держит замок, который берут задачи tokio);
//! - перед КАЖДОЙ подпиской — ожидание нуля счётчика подтверждений рыночной ленты (log_rx.rs wait_zero: +1 на время
//!   Feed::deliver рынка и незабранные читателями рынка логи; без опроса, до срока): разбор вселенной не идёт, пока
//!   рынок раздаёт блок и его читатели не забрали логи (С-2б-3 п. 1, С-2б-4);
//! - подписки, появившиеся за время раздачи, и номер блока — под ОДНИМ замком в конце (подписка после него видит
//!   номер ≥ блока, до него — получит логи блока: логи не теряются).
//!
//! Кто вызывает: node/receipts_idle.rs (поток последователя с местом яруса Background).
//! От чего зависит: receipts.rs (Feed), log_filter.rs (Filter::addresses, matches), log_rx.rs (send, wait_zero).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde_json::Value;
use serde_json::value::RawValue;
use tokio::sync::mpsc::UnboundedSender;

use super::log_filter::Filter;
use super::log_rx::Acks;
use super::receipts::Feed;

/// Индекс «адрес → номера логов» блока. Ошибок нет.
type Index = HashMap<String, Vec<usize>>;

/// Копия подписки: id, фильтр, отправитель.
type Copy = (String, Filter, UnboundedSender<Box<RawValue>>);

impl Feed {
    /// Раздача блока последователю (см. шапку). Принимает: логи, номер блока, счёт подтверждений рынка, срок ожидания
    /// рынка (None — без срока). Возвращает: false — срок вышел (номер блока не ставится). Ошибок нет.
    pub(super) fn deliver_indexed(&self, logs: &[Value], last: u64, market: &Acks, until: Option<Instant>) -> bool {
        let mut by: Index = HashMap::new();
        for (i, l) in logs.iter().enumerate() {
            if let Some(a) = l.get("address").and_then(Value::as_str) {
                by.entry(a.to_ascii_lowercase()).or_default().push(i);
            }
        }
        let all = self.copy();
        let mut gone = Vec::new();
        for (id, f, tx) in &all {
            if !market.wait_zero(until) {
                return false;
            }
            if !send_one(f, tx, logs, &by) {
                gone.push(id.clone());
            }
        }
        // Подписки, появившиеся за раздачу, и номер блока — одним замком; отправка им — уже без замка (подписка после
        // замка видит номер ≥ блока; появившаяся до него — в списке и получит логи блока).
        let seen: HashSet<&String> = all.iter().map(|c| &c.0).collect();
        let fresh = {
            let mut s = self.lock();
            for id in &gone {
                s.subs.remove(id);
            }
            let fresh: Vec<Copy> =
                s.subs.iter().filter(|(k, _)| !seen.contains(k)).map(|(k, v)| (k.clone(), v.0.clone(), v.1.clone())).collect();
            self.inner.last.send_replace(Some(last));
            fresh
        };
        for (_, f, tx) in &fresh {
            send_one(f, tx, logs, &by);
        }
        true
    }

    /// Под замком своей ленты — только копия подписок. Ошибок нет.
    fn copy(&self) -> Vec<Copy> {
        let s = self.lock();
        s.subs.iter().map(|(k, v)| (k.clone(), v.0.clone(), v.1.clone())).collect()
    }
}

/// Логи блока одной подписке по индексу (без счёта: у ленты последователя своего последователя нет). Возвращает:
/// false — приёмник снят. Ошибок нет.
fn send_one(f: &Filter, tx: &UnboundedSender<Box<RawValue>>, logs: &[Value], by: &Index) -> bool {
    let mut idx: Vec<usize> = match f.addresses() {
        Some(a) => a.iter().filter_map(|x| by.get(x)).flatten().copied().filter(|i| f.matches(&logs[*i])).collect(),
        None => (0..logs.len()).filter(|i| f.matches(&logs[*i])).collect(),
    };
    idx.sort_unstable();
    idx.is_empty() || super::receipts_count::send(tx, &idx, logs, None)
}
