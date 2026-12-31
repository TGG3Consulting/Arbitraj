//! Файл: venues/bsc_dex/pools/invalidated.rs
//! Что делает: событие ядру «пулы монеты недостоверны» (MarketEvent::Invalidated) без молчаливой потери (ревью #62).
//! Кто вызывает: pools/listen_log.rs (обрыв пачки, ошибка чтения пула).
//! От чего зависит: listen.rs (Pools: канал событий), ctx.rs.
//! Настройки: нет.
//! Решение 211: монета — адрес; ядро находит её по (площадка, тикер площадки), а тикер DEX — показное имя монеты
//! ядра из подписки (tokens.rs). Тикер события берётся по адресу монеты из текущей подписки; запись пула хранит тикер
//! на момент загрузки (он мог смениться) — он только запасной.

use crate::gateway::core_out_item::{Item, Key};
use crate::gateway::events::MarketEvent;
use crate::gateway::keep_last::{Ask, Fast, Offer};
use crate::storage::journal::Level;

use super::listen::Pools;

/// Invalidated ядру без молчаливой потери (ревью #62) и по порядку с пулами (TASKS, ревью 333/334 Н12 (1)): реестр уже
/// отмечен синхронно; набор канала ядра пуст и место есть — сразу; иначе — в конец общего набора канала ядра
/// (gateway/core_out.rs, ключ Key::Coin, не теряется): пулы монеты, ждавшие раньше, уходят до него, отданные позже —
/// после (прежде — отдельной задачей `out.send`, порядок с пулами не держался). Канал закрыт — запись в журнал.
/// Принимает: адрес монеты, запасной тикер (из записи пула). Ошибок нет.
pub fn send(p: &Pools, coin: alloy_primitives::Address, fallback: String) {
    let ticker = p.tokens.ticker_of(coin).unwrap_or(fallback);
    let ev = MarketEvent::Invalidated {
        venue: p.ctx.venue(),
        ticker: ticker.clone(),
        // Решение 211 (ревью В2): ядро находит монету по адресу, тикер — только для показа.
        address: Some(coin),
        cash: crate::core::types::Cash::Base,
    };
    let feed = &p.kept.feed;
    let r = match feed.fast(&p.out) {
        Fast::Free(permit) => {
            permit.send(ev);
            return;
        }
        Fast::Closed => Offer::Closed,
        Fast::Full | Fast::Busy => {
            let key = Key::Coin(p.kept.venue.clone(), coin);
            feed.slow(&p.out, key, Item::Event(ev), &mut Ask::new(|| true))
        }
    };
    if matches!(r, Offer::Closed | Offer::Lost) {
        let ctx = p.ctx.clone();
        tokio::spawn(async move {
            let msg = format!("{ticker}: событие «пулы недостоверны» ядру не ушло — канал событий закрыт");
            ctx.log(Level::Warn, "dex.pool", msg, None).await;
        });
    }
}

#[cfg(test)]
#[path = "invalidated_tests.rs"]
mod tests;
