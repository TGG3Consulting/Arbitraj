//! Файл: venues/bsc_dex/wallet/queue_stall.rs
//! Что делает: решение 497 (E1, spec-Q §3.2) — память застревания очереди кошелька: открыто ли застревание (Stall —
//! транзакция nonce не входит сверх send.max_wait_blocks), какие попытки nonce поданы (хеш, вид, номер, цена) — и
//! итог Resolved при освобождении очереди (чем вошло: исходная, замещение, отмена, чужая транзакция, вручную). Одна
//! память на кошелёк (живёт в wallet/nonce.rs Nonces, доступна через Slot, Hold и QueueRef). В SQLite не пишется:
//! после перезапуска застревание не восстанавливается (строка попыток nonce — шаг 11).
//! Кто вызывает: send/track_step.rs (открытие и попытки), send/settle.rs (Halted, Free), wallet/auto_release.rs (Free
//! по квитанции), wallet/deposit.rs (снятие вручную).
//! От чего зависит: core/types/send_stall.rs.
//! Настройки: нет.

use std::sync::{Arc, Mutex};

use alloy_primitives::{B256, U256};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::send_stall::wei_to_gwei;
use crate::core::types::{AttemptKind, Resolved, ResolvedBy, Stall};

/// Поданная попытка nonce: хеш, вид, номер (0 — исходная), цена, gwei.
type Attempt = (B256, AttemptKind, u32, Decimal);

/// Открытое застревание.
#[derive(Debug, Clone)]
pub struct Mem {
    pub stall: Stall,
    attempts: Vec<Attempt>,
}

/// Память застревания одного кошелька (общая для Nonces, Slot, Hold, QueueRef).
pub type StallSlot = Arc<Mutex<Option<Mem>>>;

/// Исходная транзакция для открытия застревания.
pub struct Origin<'a> {
    pub since: DateTime<Utc>,
    pub nonce: u64,
    pub op: &'a str,
    pub hash: B256,
    pub price_wei: U256,
    /// Варианты исходной с чаевыми (send/tip_variants) — тоже «исходная».
    pub aliases: Vec<B256>,
}

/// Что делает: открывает застревание (если ещё не открыто для этого nonce) — последняя поданная — исходная. Принимает:
/// память, исходную, голову узла. Возвращает: текущее Stall (с новой головой). Ошибок нет.
pub fn open(slot: &StallSlot, o: Origin<'_>, block: u64) -> Stall {
    let mut m = slot.lock().unwrap_or_else(|p| p.into_inner());
    if m.as_ref().is_none_or(|x| x.stall.nonce != o.nonce) {
        let gwei = wei_to_gwei(o.price_wei).unwrap_or_default();
        *m = Some(Mem {
            stall: Stall {
                since: o.since,
                nonce: o.nonce,
                op: o.op.to_string(),
                attempt_no: 0,
                attempt: AttemptKind::Original,
                gwei,
                block,
                gas_short: None,
                ask: None,
            },
            attempts: std::iter::once(o.hash)
                .chain(o.aliases)
                .map(|h| (h, AttemptKind::Original, 0, gwei))
                .collect(),
        });
    }
    let mem = m.as_mut().expect("открыто выше");
    mem.stall.block = block;
    mem.stall.clone()
}

/// Что делает: новая подписанная попытка — последняя поданная (номер = прошлый + 1). Принимает: память, хеш, вид, цену,
/// голову. Возвращает: Stall для события; None — застревание не открыто. Ошибок нет.
pub fn push(slot: &StallSlot, hash: B256, kind: AttemptKind, price_wei: U256, block: u64) -> Option<Stall> {
    let mut m = slot.lock().unwrap_or_else(|p| p.into_inner());
    let mem = m.as_mut()?;
    let gwei = wei_to_gwei(price_wei).unwrap_or_default();
    let no = mem.stall.attempt_no + 1;
    mem.attempts.push((hash, kind, no, gwei));
    mem.stall.attempt_no = no;
    mem.stall.attempt = kind;
    mem.stall.gwei = gwei;
    mem.stall.block = block;
    mem.stall.gas_short = None;
    Some(mem.stall.clone())
}

/// Текущее застревание (для события Halted). Ошибок нет.
pub fn current(slot: &StallSlot) -> Option<Stall> {
    slot.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|m| m.stall.clone())
}

/// Очередь свободна без известного итога — застревание забыто без события. Ошибок нет.
pub fn clear(slot: &StallSlot) {
    *slot.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Чем кончилось.
pub enum End {
    /// Вошла транзакция с этим хешем в блоке.
    Landed(B256, u64),
    /// Очередь снята человеком (кто).
    Manual(String),
    /// nonce занят, вошедшая неизвестна (квитанция без хеша): блок, если известен.
    Unknown(Option<u64>),
}

/// Что делает: очередь свободна — закрывает застревание. Принимает: память, итог. Возвращает: Resolved; None —
/// застревания не было. Вошедший хеш не из поданных попыток — Foreign. Ошибок нет.
pub fn resolve(slot: &StallSlot, end: End) -> Option<Resolved> {
    let mem = slot.lock().unwrap_or_else(|p| p.into_inner()).take()?;
    Some(resolved(&mem, end, Utc::now()))
}

/// Чистая сборка Resolved (для resolve и тестов). Ошибок нет.
pub fn resolved(mem: &Mem, end: End, now: DateTime<Utc>) -> Resolved {
    let s = &mem.stall;
    let after_s = (now - s.since).num_seconds().max(0) as u64;
    let mut r = Resolved {
        by: ResolvedBy::Foreign,
        by_who: None,
        hash: None,
        landed_no: None,
        landed_gwei: None,
        op: s.op.clone(),
        nonce: s.nonce,
        block: None,
        attempt_no: s.attempt_no,
        after_s,
    };
    match end {
        End::Manual(who) => {
            r.by = ResolvedBy::Manual;
            r.by_who = Some(who);
        }
        End::Unknown(block) => r.block = block,
        End::Landed(hash, block) => {
            r.hash = Some(hash);
            r.block = Some(block);
            if let Some((_, kind, no, gwei)) = mem.attempts.iter().find(|a| a.0 == hash) {
                r.by = match kind {
                    AttemptKind::Original => ResolvedBy::Original,
                    AttemptKind::Replace => ResolvedBy::Replace,
                    AttemptKind::Cancel => ResolvedBy::Cancel,
                };
                r.landed_no = Some(*no);
                r.landed_gwei = Some(*gwei);
            }
        }
    }
    r
}

#[cfg(test)]
#[path = "queue_stall_tests.rs"]
mod tests;
