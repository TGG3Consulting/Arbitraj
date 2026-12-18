//! Файл: venues/bsc_dex/wallet/events_ready.rs
//! Что делает: решение 576 (бывш. 517 release-1216) — единая точка выпуска изменений баланса кошелька ядру (MarketEvent::Balance) для обеих
//! веток wallet/events.rs: и по новой голове сети, и сразу по пришедшему логу Transfer, если блок лога уже не выше
//! головы (или голова поднята по проверенной квитанции — wallet/events_lift.rs). Раньше перевод, пришедший после
//! головы N, ждал головы N+1 или следующего опроса bsc.blocks_poll_ms. Правило выпуска прежнее:
//! блок перевода ≤ голова − send.deposit_confirmations.
//! Здесь же — отсечка повторов: ключ (tx, logIndex, blockHash), уже выпущенный или ждущий, второй Balance не даёт.
//! Замер dex.balance_event_timing (Info, журнал) — у каждого выпущенного поступления не своей транзакцией: голова при
//! приходе лога, источник выпуска, подъём головы, времена и запросы к узлу (ожидание места / сам запрос, req_trail).
//! Работает для любой сети площадки DEX (bsc_dex, base_dex, arb_dex, eth_dex…): настройки читаются у окружения своей
//! площадки (send.deposit_confirmations [площадка], bsc.blocks_poll_ms — вся система + площадка, решение 435).
//! Кто вызывает: wallet/events.rs. Тесты — events_ready_tests.rs (записи 11.12.2026).
//! От чего зависит: events_log.rs (Move), events_tx.rs (Senders, change), inflows.rs, node/req_trail.rs, pools/listen.rs.
//! Настроек нет (send.deposit_confirmations читает events.rs, send.deposit_head_lift — events_lift.rs).

use std::collections::{HashMap, HashSet};

use alloy_primitives::{Address, B256};
use chrono::Utc;
use serde_json::json;

use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::node::req_trail::Trail;
use super::super::pools::listen::Pools;
use super::events_log::Move;
use super::events_tx::Senders;
use super::inflows::Inflows;

/// Ключ лога для отсечки повторов: хеш транзакции, номер лога, хеш блока (другая версия блока — другой ключ).
pub type Key = (B256, u64, Option<B256>);

/// Ключ лога перевода. Ошибок нет.
pub fn key(mv: &Move) -> Key {
    (mv.key.0, mv.key.1, mv.block_hash)
}

/// Перевод, проверенный по квитанции и ждущий выпуска, с замером.
pub struct Waiting {
    pub mv: Move,
    /// Своя транзакция кошелька (не зачисление).
    pub own: bool,
    /// Голова сети в момент прихода лога (None — ещё не было).
    pub head_seen: Option<u64>,
    /// Начало и конец проверки отправителя (мкс Unix), момент постановки в ожидание.
    pub t_own: (i64, i64),
    pub t_push: i64,
    /// Подъём головы: None — не делался; Some(Ok) — поднята; Some(Err) — причина отказа.
    pub lifted: Option<Result<(), String>>,
    /// Запросы к узлу этого перевода (очередь темпа / сам запрос).
    pub trail: Trail,
}

/// Состояние сессии событий кошелька.
#[derive(Default)]
pub struct Book {
    pub pending: Vec<Waiting>,
    pub emitted: Emitted,
    pub senders: Senders,
    /// Токены с неразобранными decimals — пропускаются до переподключения.
    pub bad: HashSet<Address>,
}

impl Book {
    /// Лог уже ждёт выпуска или уже выпущен (повтор). Ошибок нет.
    pub fn seen(&self, k: &Key) -> bool {
        self.emitted.has(k) || self.pending.iter().any(|w| key(&w.mv) == *k)
    }
}

/// Выпущенные ключи → номер блока.
#[derive(Default)]
pub struct Emitted(HashMap<Key, u64>);

impl Emitted {
    pub fn has(&self, k: &Key) -> bool {
        self.0.contains_key(k)
    }
    pub fn add(&mut self, k: Key, block: u64) {
        self.0.insert(k, block);
    }
    pub fn remove(&mut self, k: &Key) {
        self.0.remove(k);
    }
    /// Хеши транзакций выпущенного — квитанции их держатся (второй лог той же транзакции без запроса). Ошибок нет.
    pub fn txs(&self) -> impl Iterator<Item = B256> + '_ {
        self.0.keys().map(|k| k.0)
    }
    /// Очистка: остаются ключи транзакций, ещё ждущих выпуска, и блоков не глубже top − need (окно need+1 блок).
    /// Принимает: ждущие хеши, голову выпуска, подтверждения. Ошибок нет.
    pub fn keep(&mut self, waiting: &[B256], top: u64, need: u64) {
        let edge = top.saturating_sub(need);
        self.0.retain(|k, b| *b >= edge || waiting.contains(&k.0));
    }
}

/// Что делать с переводом, пришедшим логом.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rx {
    /// Голова уже не ниже блока: выпуск по ней (top).
    Flush(u64),
    /// Головы N ещё нет и подтверждений не нужно: поднять голову по блоку (сверка хеша), затем выпуск по N.
    Lift,
    /// Ждать новой головы (подтверждения нужны, а их блоков ещё нет).
    Wait,
}

/// Правило ветки лога. Принимает: голову (None — не было), блок перевода, send.deposit_confirmations, подъём головы
/// включён (send.deposit_head_lift, events_lift::enabled; перенос 576: «нет» — ждать опроса головы, как до 576).
/// При need > 0 голова никогда не поднимается выше доказанного квитанцией N — ожидание подтверждений не ослабляется.
pub fn rx_step(head: Option<u64>, block: u64, need: u64, lift: bool) -> Rx {
    match head {
        Some(h) if h >= block => Rx::Flush(h),
        _ if need == 0 && lift => Rx::Lift,
        _ => Rx::Wait,
    }
}

/// Готовые к выпуску (блок ≤ done) забираются из ожидания по порядку; остальные остаются. Ошибок нет.
pub fn take_ready(pending: &mut Vec<Waiting>, done: u64) -> Vec<Waiting> {
    let (ready, rest): (Vec<_>, Vec<_>) = pending.drain(..).partition(|w| w.mv.block <= done);
    *pending = rest;
    ready
}

/// Откуда выпуск: ветка лога или ветка головы.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Rx,
    Heads,
}

/// Микросекунды Unix сейчас. Ошибок нет.
pub fn now_us() -> i64 {
    Utc::now().timestamp_micros()
}

/// Что делает: выпускает готовое (блок ≤ top − need) ядру, помнит выпущенное, чистит квитанции и окно повторов.
/// Принимает: окружение, ожидаемые поступления, состояние, кошелёк, голову выпуска, подтверждения, источник.
/// Ошибок не возвращает: токен с неразобранными decimals — одна запись в журнал, дальше его события пропускаются.
pub async fn flush(p: &Pools, inflows: &Inflows, book: &mut Book, wallet: Address, top: u64, need: u64, src: Source) {
    let Some(done) = top.checked_sub(need) else { return };
    for w in take_ready(&mut book.pending, done) {
        let mv = &w.mv;
        match super::events_tx::change(&p.ctx, &p.tokens, mv, w.own).await {
            Ok(b) => {
                if mv.inbound && !w.own && inflows.waiting(mv.token)
                    && let (Some(chain), Some(receipt)) = (p.ctx.chain_id(), book.senders.receipt(mv, wallet))
                {
                    inflows.remember(mv.token, chain, wallet, mv.tx, receipt, top - mv.block);
                }
                let _ = p.out.send(MarketEvent::Balance(b)).await;
                book.emitted.add(key(mv), mv.block);
                if mv.inbound && !w.own {
                    timing(p, &w, src, now_us()).await;
                }
            }
            Err(e) => {
                if book.bad.insert(mv.token) {
                    let msg = format!("{} — события токена {} дальше пропускаются до переподключения", e.message, mv.token);
                    p.ctx.log(Level::Warn, "dex.balance_event", msg, None).await;
                }
            }
        }
    }
    let mut waiting: Vec<B256> = book.pending.iter().map(|w| w.mv.tx).collect();
    book.emitted.keep(&waiting, top, need);
    waiting.extend(book.emitted.txs());
    book.senders.keep(&waiting);
}

/// Замер выпуска поступления — строка dex.balance_event_timing. Ошибок не возвращает.
async fn timing(p: &Pools, w: &Waiting, src: Source, sent: i64) {
    let steps: Vec<_> = w.trail.take().iter()
        .map(|s| json!({"calls": s.calls, "wait_us": s.wait.as_micros() as u64, "send_us": s.send.as_micros() as u64}))
        .collect();
    let lifted = match &w.lifted {
        None => json!(null),
        Some(Ok(())) => json!("да"),
        Some(Err(why)) => json!(why),
    };
    let data = json!({
        "tx": w.mv.tx, "log_index": w.mv.key.1, "block": w.mv.block,
        "source": if src == Source::Rx { "rx" } else { "heads" },
        "head_seen": w.head_seen, "lifted": lifted,
        "t_own_start_us": w.t_own.0, "t_own_done_us": w.t_own.1, "t_push_us": w.t_push, "t_balance_sent_us": sent,
        "node": steps,
    });
    let msg = format!("Зачисление {} (блок {}): выпуск через {} мкс после лога", w.mv.tx, w.mv.block, sent - w.t_own.0);
    p.ctx.log(Level::Info, "dex.balance_event_timing", msg, Some(data)).await;
}

#[cfg(test)]
#[path = "events_ready_tests.rs"]
mod tests;
