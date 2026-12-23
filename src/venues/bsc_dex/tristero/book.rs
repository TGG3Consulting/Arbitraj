//! Билеты подписываемых ордеров Tristero по кошельку (ключ — (кошелёк, digest EIP-712) = RouteMode::Tristero(Some(id))).
//! take однократен: одна подпись — одна сделка; истёкшие ордера удаляются при каждой записи.
//! Кто вызывает: market.rs (put), execute.rs (take). От чего зависит: wire.rs. Настройки: нет.
use super::wire::Order;
use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Ордер к подписи и условия сделки, под которые он получен.
#[derive(Clone, Debug)]
pub(in crate::venues::bsc_dex) struct Ticket {
    pub order: Order,
    pub qty: Decimal,
    /// (decimals монеты, decimals валюты сети).
    pub decimals: (u8, u8),
    pub generation: u64,
}

/// Билеты по (кошельку, digest).
type Rows = HashMap<(Address, B256), Arc<Ticket>>;
#[derive(Clone, Default)]
pub(in crate::venues::bsc_dex) struct Book {
    rows: Arc<Mutex<Rows>>,
}
impl Book {
    /// Что делает: кладёт билет под ключом (кошелёк, digest), убирая истёкшие.
    pub(super) fn put(&self, t: Ticket) {
        let now = chrono::Utc::now().timestamp().max(0) as u64;
        let mut rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        rows.retain(|_, v| v.order.q.deadline > now);
        rows.insert((t.order.owner, t.order.digest()), Arc::new(t));
    }
    /// Что делает: забирает билет под исполнение. Возвращает: None — нет или уже взят.
    pub(super) fn take(&self, who: Address, id: B256) -> Option<Arc<Ticket>> {
        self.rows.lock().ok()?.remove(&(who, id))
    }
}
