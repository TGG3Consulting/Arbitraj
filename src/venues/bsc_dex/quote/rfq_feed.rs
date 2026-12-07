//! Файл: venues/bsc_dex/quote/rfq_feed.rs
//! Что делает: общие короткоживущие публичные наблюдения цен RFQ по запросу (PricesAt: один запрос на ключ —
//! направление, сторона, объём; остальные читают его итог), резервации пар по кошельку (Pending) и паузы адреса
//! сервера после 429 / 503 с Retry-After (Endpoint). Новый публичный запрос не начинается, когда идущих запросов этого
//! источника уже dex.rfq_inflight_max — причина «предел одновременных RFQ» уходит в журнал (tracing).
//! Кто вызывает: dexalot/automatic_feed.rs (Dexalot RFQ), airswap/indicative.rs и airswap/book.rs (AirSwap RFQ).
//! От чего зависит: ctx.rs (сеть, поколение настроек, срок), secrets/vault (поколение ключей), tokio.
//! Настройки: dex.rfq_inflight_max [площадка DEX] (обязательная для нового запроса: не задана — новый публичный
//! запрос RFQ не начинается, причина — в журнале).
use crate::venues::bsc_dex::ctx::Ctx;
use alloy_primitives::Address;
use rust_decimal::Decimal;
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch, time::Instant};
pub(in crate::venues::bsc_dex) type Identity = (u64, u64, u64);
pub(in crate::venues::bsc_dex) type Direction = (Identity, Address, Address);
/// Что делает: предел одновременных публичных запросов RFQ одного источника на площадке (dex.rfq_inflight_max).
/// Принимает: окружение площадки. Возвращает: предел; None — настройка не задана (причина — в журнале, новый запрос не
/// начинается). Ошибок нет.
pub(in crate::venues::bsc_dex) fn inflight_max(c: &Ctx) -> Option<usize> {
    match c.int("dex.rfq_inflight_max") {
        Ok(n) => Some(usize::try_from(n).unwrap_or(usize::MAX)),
        Err(e) => {
            tracing::info!(
                venue = c.place.id,
                "предел одновременных RFQ не задан: новый запрос RFQ не начат — {}",
                e.message
            );
            None
        }
    }
}
/// Что делает: ключ поколения — сеть площадки, поколение настроек, поколение ключей. Принимает: окружение.
/// Возвращает: ключ; None — сеть площадки не задана. Ошибок нет.
pub(in crate::venues::bsc_dex) fn identity(c: &Ctx) -> Option<Identity> {
    Some((
        c.chain_id()?,
        c.settings.generation(),
        crate::secrets::vault::generation(),
    ))
}
type Prices<V> = HashMap<(Direction, bool, Decimal), (Instant, watch::Receiver<Option<Option<V>>>)>;
pub(in crate::venues::bsc_dex) struct PricesAt<V>(Arc<Mutex<Prices<V>>>);
impl<V> Default for PricesAt<V> {
    fn default() -> Self {
        Self(Arc::default())
    }
}
impl<V> Clone for PricesAt<V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<V: Clone + Send + Sync + 'static> PricesAt<V> {
    /// Что делает: наблюдение цены без промежуточных обновлений (как progress). Принимает: ключ, срок, ждать ли
    /// итога, предел одновременных запросов (inflight_max), загрузку. Возвращает: цену или None. Ошибок нет.
    pub(in crate::venues::bsc_dex) async fn observe<F>(
        &self,
        key: (Direction, bool, Decimal),
        ttl: Duration,
        wait: bool,
        max: usize,
        load: F,
    ) -> Option<V>
    where
        F: Future<Output = Option<V>> + Send + 'static,
    {
        self.progress(key, ttl, wait, max, move |_| load).await
    }
    /// Что делает: один публичный запрос на ключ; идущий запрос читается всеми. Новый запрос не начинается, когда
    /// идущих уже max (dex.rfq_inflight_max) — причина «предел одновременных RFQ» в журнале, итог None.
    /// Принимает: ключ, срок (ttl), ждать ли итога, предел, загрузку с каналом промежуточных обновлений.
    /// Возвращает: цену или None (нет цены, срок вышел, предел). Ошибок нет.
    pub(in crate::venues::bsc_dex) async fn progress<L, F>(
        &self,
        key: (Direction, bool, Decimal),
        ttl: Duration,
        wait: bool,
        max: usize,
        load: L,
    ) -> Option<V>
    where
        L: FnOnce(watch::Sender<Option<Option<V>>>) -> F + Send + 'static,
        F: Future<Output = Option<V>> + Send + 'static,
    {
        let now = Instant::now();
        let mut rx = {
            let mut prices = self.0.lock().ok()?;
            prices.retain(|_, (end, _)| *end > now);
            if let Some((_, rx)) = prices.get(&key) {
                rx.clone()
            } else {
                let inflight = prices
                    .values()
                    .filter(|(_, r)| r.has_changed().is_ok())
                    .count();
                if inflight >= max {
                    tracing::info!(
                        chain = key.0.0.0,
                        "предел одновременных RFQ: идёт {inflight} из {max} (dex.rfq_inflight_max) — новый запрос RFQ не начат"
                    );
                    return None;
                }
                let (tx, rx) = watch::channel(None);
                prices.insert(key, (now + ttl + ttl, rx.clone()));
                tokio::spawn(async move {
                    let value = tokio::time::timeout(ttl, load(tx.clone()))
                        .await
                        .ok()
                        .flatten();
                    if value.is_some() || tx.borrow().is_none() {
                        let _ = tx.send(Some(value));
                    }
                });
                rx
            }
        };
        if wait && rx.borrow().is_none() {
            tokio::time::timeout(ttl, rx.changed()).await.ok()?.ok()?
        }
        let result = rx.borrow().clone();
        result.flatten()
    }
}
type Reservations = HashMap<(Direction, Address), Instant>;
#[derive(Clone, Default)]
pub(in crate::venues::bsc_dex) struct Pending(Arc<Mutex<Reservations>>);
impl Pending {
    pub(in crate::venues::bsc_dex) fn acquire(
        &self,
        key: (Direction, Address),
        now: Instant,
        period: Duration,
    ) -> bool {
        let Ok(mut b) = self.0.lock() else {
            return false;
        };
        b.retain(|_, end| *end > now);
        if let std::collections::hash_map::Entry::Vacant(entry) = b.entry(key) {
            entry.insert(now + period);
            true
        } else {
            false
        }
    }
    pub(in crate::venues::bsc_dex) fn hold(&self, key: (Direction, Address), expiry: u64) {
        let secs = expiry.saturating_sub(chrono::Utc::now().timestamp().max(0) as u64);
        if let Some(end) = Instant::now().checked_add(Duration::from_secs(secs))
            && let Ok(mut b) = self.0.lock()
        {
            b.entry(key)
                .and_modify(|v| *v = (*v).max(end))
                .or_insert(end);
        }
    }
}
type Waits = Mutex<HashMap<(String, u64), Instant>>;
pub(in crate::venues::bsc_dex) struct Endpoint {
    key: (String, u64),
    wait: Duration,
}
impl Endpoint {
    fn waits() -> &'static Waits {
        static W: std::sync::OnceLock<Waits> = std::sync::OnceLock::new();
        W.get_or_init(Default::default)
    }
    pub(in crate::venues::bsc_dex) fn available(url: &reqwest::Url, c: &Ctx) -> Option<Self> {
        let key = (url.as_str().trim_end_matches('/').to_owned(), c.chain_id()?);
        let mut rows = Self::waits().lock().ok()?;
        let now = Instant::now();
        rows.retain(|_, v| *v > now);
        (!rows.contains_key(&key)).then_some(Self {
            key,
            wait: c.timeout().ok()?,
        })
    }
    pub(in crate::venues::bsc_dex) fn record(self, reply: &crate::gateway::http::Reply) {
        if reply.status.as_u16() != 429
            && (reply.status.as_u16() != 503 || reply.retry_after_s.is_none())
        {
            return;
        }
        let delay = reply
            .retry_after_s
            .map(Duration::from_secs)
            .unwrap_or(self.wait);
        if let Some(end) = Instant::now().checked_add(delay)
            && let Ok(mut rows) = Self::waits().lock()
        {
            rows.entry(self.key)
                .and_modify(|v| *v = (*v).max(end))
                .or_insert(end);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn first_responding_maker_survives_a_second_makers_failure() {
        let levels = PricesAt::<u8>::default();
        let key = (
            ((1, 3, 4), Address::repeat_byte(1), Address::repeat_byte(2)),
            false,
            Decimal::ONE,
        );
        let ttl = Duration::from_secs(5);
        let (proceed, rx) = tokio::sync::oneshot::channel();
        let (done, finished) = tokio::sync::oneshot::channel();
        let price = levels
            .progress(key, ttl, true, 4, move |updates| async move {
                updates.send_replace(Some(Some(19)));
                rx.await.ok()?;
                let _ = done.send(());
                None
            })
            .await;
        assert_eq!(price, Some(19));
        proceed.send(()).unwrap();
        finished.await.unwrap();
        assert_eq!(
            levels.observe(key, ttl, false, 4, async { None }).await,
            Some(19)
        );
    }
    #[tokio::test]
    async fn healthy_alternative_returns_before_public_io_and_shared_reader_reuses_result() {
        let levels = PricesAt::<u8>::default();
        let key = (
            (
                (8453, 2, 1),
                Address::repeat_byte(1),
                Address::repeat_byte(2),
            ),
            true,
            Decimal::ONE,
        );
        let (tx, rx) = tokio::sync::oneshot::channel();
        let ttl = Duration::from_secs(10);
        assert!(
            levels
                .observe(key, ttl, false, 4, async { rx.await.ok() })
                .await
                .is_none()
        );
        tx.send(42).unwrap();
        assert_eq!(
            levels
                .observe(key, ttl, true, 4, async { panic!("duplicate read") })
                .await,
            Some(42)
        );
    }
}
