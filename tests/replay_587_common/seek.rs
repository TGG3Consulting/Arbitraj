//! Файл: tests/replay_587_common/seek.rs
//! Что делает: решение 624 — что площадка записи отвечает о выводе и приходе после перезапуска бота:
//! - отправитель: строки истории выводов MEXC (rows); вывод по номеру перевода выбирает рабочий код адаптера
//!   (venues/mexc/history.rs of_rows). Строк нет — «искать не умеет», как у прочих бирж;
//! - получатель: приход «ещё не виден» (hold); приходы по хешу (events), каждому хешу — своя сумма.
//!
//! Кто вызывает: tests/replay_587_common/mod.rs, tests/core_return_*_624.rs. От чего зависит: arb::venues::mexc, arb::gateway.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use arb::core::types::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::pending::PendingRef;
use arb::venues::mexc::history::of_rows;
use rust_decimal::Decimal;
use serde_json::Value;

/// Записанный перевод: хеш и сколько пришло.
#[derive(Clone)]
pub struct Moved {
    pub hash: String,
    pub credited: Decimal,
}

#[derive(Default)]
pub struct Seek {
    pub rows: Vec<Value>,
    pub events: HashMap<String, Decimal>,
    pub hold: AtomicBool,
    /// Пароль секретов ещё не введён; сколько следующих ответов истории не разобрать.
    pub locked: AtomicBool,
    /// Нет связи с получателем.
    pub down: AtomicBool,
    /// Сколько получатель думает над ответом.
    pub delay_ms: AtomicU64,
    pub garbled: AtomicUsize,
    /// О чём спрашивали по номеру перевода.
    pub sought: Mutex<Vec<String>>,
    /// Найденные выводы по ID площадки.
    pub found: Mutex<HashMap<String, Transfer>>,
}

impl Seek {
    /// Вывод по номеру перевода.
    pub fn withdrawal(&self, at: &VenueId, r: WithdrawRequest, p: &PendingRef) -> GatewayResult<Option<Transfer>> {
        self.sought.lock().unwrap().push(r.deal_id.clone());
        let Some(since) = p.sent_at_s.filter(|_| p.client_id.is_none() && !self.rows.is_empty()) else {
            let text = "площадка не умеет искать вывод";
            return Err(GatewayError::new(ErrorCode::NotApplicable, Some(at.clone()), text));
        };
        if self.locked.load(Ordering::SeqCst) {
            return Err(GatewayError::new(ErrorCode::SecretsLocked, Some(at.clone()), "секреты не разблокированы"));
        }
        if self.garbled.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok() {
            return Err(GatewayError::new(ErrorCode::BadResponse, Some(at.clone()), "ответ не разобран"));
        }
        let got = of_rows(at.clone(), &self.rows, &r, since * 1000)?;
        if let Some(t) = &got {
            self.found.lock().unwrap().insert(t.venue_ref.clone(), t.clone());
        }
        Ok(got)
    }

    pub fn status(&self, id: &str) -> Option<Transfer> {
        self.found.lock().unwrap().get(id).cloned()
    }

    /// Приход по хешу; None — спросить запись перевода площадки.
    pub async fn credit(&self, at: &VenueId, asset: &Asset, tx: &str) -> Option<GatewayResult<Transfer>> {
        tokio::time::sleep(Duration::from_millis(self.delay_ms.load(Ordering::SeqCst))).await;
        if self.down.load(Ordering::SeqCst) {
            return Some(Err(GatewayError::new(ErrorCode::Unreachable, Some(at.clone()), "нет связи")));
        }
        if self.hold.load(Ordering::SeqCst) {
            return Some(Err(GatewayError::new(ErrorCode::DepositNotCredited, Some(at.clone()), "ещё не видно")));
        }
        let amount = *self.events.get(tx)?;
        Some(Ok(Transfer {
            venue: at.clone(),
            asset: asset.clone(),
            network: "BEP20".into(),
            amount,
            status: TransferStatus::Credited,
            venue_ref: String::new(),
            tx_hash: Some(tx.into()),
            fee: None,
            updated_at: chrono::Utc::now(),
        }))
    }
}
