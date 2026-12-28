//! Файл: gateway/deep_book.rs
//! Что делает: решение 751 — самый полный стакан биржи одним публичным запросом REST (контракт deeper, quote_deep):
//! • Deeper — что биржа может дать глубже стакана, который уже есть у ядра;
//! • deeper — общий выбор ступеней для адаптеров: короткий ответ REST — стакан весь; у потока «строк меньше обычного» ничего не
//!   доказывает (удаляет и досылает ли биржа уровни у края окна, в документации не сказано) — запрос идёт;
//! • snapshot — снимок самого полного стакана: сколько строк просили и весь ли это стакан; время снимка — отправка запроса, а не
//!   разбор ответа: наш ордер, ушедший во время запроса, новее снимка (core/sell_turn_last.rs after).
//! Кто вызывает: адаптеры бирж (venues/*/mod.rs), core/deep_book*.rs, core/trade_ops.rs.
//! От чего зависит: gateway/frozen.rs, core/types.
//! Настройки: нет (наибольшее число строк — предел протокола биржи, константа адаптера со ссылкой на документацию).

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{OrderBook, Quote};

use super::errors::GatewayResult;
use super::frozen::{FrozenBook, FrozenQuote, QuoteSnapshot};

/// Что биржа может дать глубже стакана, который уже есть.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deeper {
    /// Глубже взять нечем: сколько покупателей ниже — не известно.
    Unknown,
    /// Стакан уже весь: ниже покупателей нет.
    Whole,
    /// Сколько строк просить, по возрастанию (не пусто).
    Ask(&'static [u32]),
}

/// Самый полный стакан: сколько строк просили и весь ли он.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    pub rows: u32,
    /// Пришло меньше, чем биржа отдаёт самое большее, — ниже покупателей нет.
    pub whole: bool,
}

/// Что делает: ступени запроса глубже имеющегося стакана. Принимает: сколько строк покупателей есть, снимок ли это REST,
/// сколько строк просит обычный REST (venue.depth_levels; None — не прочитать), ступени биржи по возрастанию. Ошибок нет.
pub fn deeper(seen: usize, rest: bool, ordinary: Option<u64>, steps: &'static [u32]) -> Deeper {
    let ordinary = ordinary.filter(|_| rest).map_or(0, |n| n as usize);
    if seen < ordinary {
        return Deeper::Whole;
    }
    let from = steps.partition_point(|s| *s as usize <= seen);
    match &steps[from..] {
        [] => Deeper::Unknown,
        more => Deeper::Ask(more),
    }
}

/// Снимок самого полного стакана.
struct Deep {
    inner: FrozenBook,
    asked: Asked,
}

/// Что делает: снимок из стакана, посчитанного тем же планом комиссии, что обычный (book.rs frozen адаптера). Принимает: его,
/// время отправки запроса, сколько строк просили, сколько строк биржа отдаёт самое большее (обычно — столько же).
/// Возвращает: снимок для ядра. Ошибок нет.
pub fn snapshot(mut inner: FrozenBook, sent: DateTime<Utc>, rows: u32, most: u32) -> QuoteSnapshot {
    inner.book.received_at = sent;
    inner.taken_at = sent;
    let whole = inner.book.bids.len() < rows.min(most) as usize;
    Arc::new(Deep { inner, asked: Asked { rows, whole } })
}

#[async_trait]
impl FrozenQuote for Deep {
    async fn quote(&self, qty: Decimal) -> GatewayResult<Quote> {
        Ok(self.inner.price(qty))
    }

    fn book(&self) -> Option<&OrderBook> {
        Some(&self.inner.book)
    }

    fn taken_at(&self) -> DateTime<Utc> {
        self.inner.taken_at
    }

    fn describe(&self) -> String {
        format!("{}, просили {}", self.inner.describe(), self.asked.rows)
    }

    fn asked(&self) -> Option<Asked> {
        Some(self.asked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: &[u32] = &[1000, 5000];

    #[test]
    fn only_a_short_rest_reply_is_the_whole_book() {
        // Снимок REST: просили 20, пришло 19 — весь; 20 — может быть глубже.
        assert_eq!(deeper(19, true, Some(20), STEPS), Deeper::Whole);
        assert_eq!(deeper(20, true, Some(20), STEPS), Deeper::Ask(STEPS));
        // Поток: и 3 строки ничего не доказывают.
        assert_eq!(deeper(3, false, Some(20), STEPS), Deeper::Ask(STEPS));
        // Поток Gate даёт 50 при настройке 100: просить есть что.
        assert_eq!(deeper(50, false, Some(100), &[100]), Deeper::Ask(&[100]));
        assert_eq!(deeper(100, false, Some(100), &[100]), Deeper::Unknown);
        assert_eq!(deeper(1000, false, None, STEPS), Deeper::Ask(&STEPS[1..]));
        assert_eq!(deeper(20, true, Some(20), &[]), Deeper::Unknown);
    }
}
