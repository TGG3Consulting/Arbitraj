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
use crate::core::types::{AttemptKind, GasShort, Resolved, ResolvedBy, Stall};

use super::super::send::track_util::Resend;

/// Поданная попытка nonce: хеш, вид, номер (0 — исходная), цена, gwei.
type Attempt = (B256, AttemptKind, u32, Decimal);

/// Будущее подающего: Some — отмена подписана и подана, дальше её подаёт остановленная очередь.
pub type FeedFut = std::pin::Pin<Box<dyn std::future::Future<Output = Option<Resend>> + Send>>;

/// Решение 497 (Q3): подающий отмену после поступления монеты газа (send/gas_feed.rs make).
#[derive(Clone)]
pub struct Feed {
    /// send.max_wait_blocks — раз во сколько блоков пробовать.
    pub every: u64,
    /// Попытка на голове узла.
    pub run: Arc<dyn Fn(u64) -> FeedFut + Send + Sync>,
}

/// Открытое застревание.
#[derive(Clone)]
pub struct Mem {
    pub stall: Stall,
    attempts: Vec<Attempt>,
    /// Решение 497 (Q3): подающий при нехватке газа (только вместе со stall.gas_short).
    feed: Option<Feed>,
    /// Доделка шага 9: нехватка изменилась (пришло меньше нужного) — событие ещё не отправлено.
    short_changed: bool,
    /// Решение 497 (M1): канал знака человека на вопрос «Продать?» (nonce вопроса) — трекер ждёт его.
    ask_tx: Option<(u64, tokio::sync::mpsc::UnboundedSender<bool>)>,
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
            feed: None,
            short_changed: false,
            ask_tx: None,
        });
    }
    let mem = m.as_mut().expect("открыто выше");
    mem.stall.block = block;
    mem.stall.clone()
}

/// Что делает: новая подписанная попытка — последняя поданная (номер = прошлый + 1). Принимает: память, хеш, вид, цену,
/// голову. Возвращает: Stall для события; None — застревание не открыто. Ошибок нет.
pub fn push(
    slot: &StallSlot,
    hash: B256,
    kind: AttemptKind,
    price_wei: U256,
    block: u64,
) -> Option<Stall> {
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

/// Что делает: решение 497 (Q3) — нехватка газа на отмену и подающий. Принимает: память, нехватку, подающего.
/// Ошибок нет; застревание не открыто — ничего.
pub fn set_short(slot: &StallSlot, short: GasShort, feed: Feed) {
    if let Some(m) = slot.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        m.stall.gas_short = Some(short);
        m.feed = Some(feed);
    }
}

/// Что делает: доделка шага 9 — после попытки подающего нехватка пересчитана: изменилась (есть / нужно) — запомнить и
/// пометить для события. Принимает: память, новую нехватку. Ошибок нет.
pub fn update_short(slot: &StallSlot, short: GasShort) {
    if let Some(m) = slot.lock().unwrap_or_else(|p| p.into_inner()).as_mut()
        && m.stall.gas_short.as_ref() != Some(&short)
    {
        m.stall.gas_short = Some(short);
        m.short_changed = true;
    }
}

/// Нехватка изменилась с прошлого события — снять пометку. Возвращает: true — слать событие. Ошибок нет.
pub fn take_changed(slot: &StallSlot) -> bool {
    slot.lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_mut()
        .is_some_and(|m| std::mem::take(&mut m.short_changed))
}

/// Что делает: решение 497 (M1) — вопрос «Продать?» задан (Some: вопрос и канал знака) или снят (None). Принимает:
/// память, вопрос, голову. Возвращает: Stall для события. Ошибок нет.
pub fn ask(
    slot: &StallSlot,
    q: Option<(
        crate::core::types::GasAsk,
        tokio::sync::mpsc::UnboundedSender<bool>,
    )>,
    block: u64,
) -> Option<Stall> {
    let mut g = slot.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.as_mut()?;
    match q {
        Some((a, tx)) => {
            m.ask_tx = Some((a.nonce, tx));
            m.stall.ask = Some(a);
        }
        None => {
            m.ask_tx = None;
            m.stall.ask = None;
        }
    }
    m.stall.block = block;
    Some(m.stall.clone())
}

/// Что делает: решение 497 (M1) — знак человека трекеру (контракт manual_gas). Принимает: память, nonce вопроса,
/// да/нет. Возвращает: true — передан; false — вопроса по этому nonce нет. Ошибок нет.
pub fn answer(slot: &StallSlot, nonce: u64, yes: bool) -> bool {
    let g = slot.lock().unwrap_or_else(|p| p.into_inner());
    match g.as_ref().and_then(|m| m.ask_tx.as_ref()) {
        Some((n, tx)) if *n == nonce => tx.send(yes).is_ok(),
        _ => false,
    }
}

/// Подающий при нехватке газа (None — нехватки нет). Ошибок нет.
pub fn feed(slot: &StallSlot) -> Option<Feed> {
    slot.lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .and_then(|m| m.feed.clone())
}

/// Что делает: монета газа пришла, отмена подана — нехватка снята, попытка записана. Принимает: память, хеш и цену
/// поданной отмены, голову. Возвращает: Stall для события (gas_short None). Ошибок нет.
pub fn funded(slot: &StallSlot, hash: B256, price_wei: U256, block: u64) -> Option<Stall> {
    if let Some(m) = slot.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        m.feed = None;
    }
    push(slot, hash, AttemptKind::Cancel, price_wei, block)
}

/// Текущее застревание (для события Halted). Ошибок нет.
pub fn current(slot: &StallSlot) -> Option<Stall> {
    slot.lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|m| m.stall.clone())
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
