//! Файл: core/return_depth_book.rs
//! Что делает: решение 682 — снимок биржи, в котором первые `off` монет уже проданы нашими же сделками: наша котировка — разность полной и
//! их (ride_marginal.rs) по тому же снимку, второго запроса нет. Стакан внутри прежний: худшую цену нашей части считать по `off` + наше.
//! Кто вызывает: return_depth.rs (Ahead::cex), manual_price/near.rs («Запрос цены», решение 732). От чего зависит: exec_book.rs (Book),
//! ride_marginal.rs, gateway/frozen.rs. Настроек нет.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{OrderBook, Quote};
use crate::gateway::errors::GatewayResult;
use crate::gateway::frozen::{FrozenQuote, QuoteSnapshot};

use super::exec_book::Book;
use super::ride_marginal::marginal;

/// Снимок биржи, в котором первые `off` монет уже проданы.
struct After {
    inner: QuoteSnapshot,
    off: Decimal,
}

#[async_trait::async_trait]
impl FrozenQuote for After {
    async fn quote(&self, qty: Decimal) -> GatewayResult<Quote> {
        if self.off.is_zero() {
            return self.inner.quote(qty).await;
        }
        let total = self.inner.quote(self.off + qty).await?;
        Ok(marginal(&total, &self.inner.quote(self.off).await?, qty, self.off))
    }
    fn book(&self) -> Option<&OrderBook> {
        self.inner.book()
    }
    fn taken_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.inner.taken_at()
    }
    fn describe(&self) -> String {
        self.inner.describe()
    }
    /// Решение 751: самый полный ли это стакан — из снимка внутри.
    fn asked(&self) -> Option<crate::gateway::deep_book::Asked> {
        self.inner.asked()
    }
}

/// Тот же снимок после соседей (шапка). Ошибки: как у View::within.
pub(super) fn after(b: &Book, off: Decimal) -> Result<Book, String> {
    Ok(Book { snap: b.snap.wrap(|inner| Arc::new(After { inner, off }))?, rest: b.rest })
}
