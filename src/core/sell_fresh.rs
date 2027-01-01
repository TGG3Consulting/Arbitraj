//! Файл: core/sell_fresh.rs
//! Что делает: решение 497 Q4 (утро ETH 04.12.2026, сделка 20261204070008581ETH: 12 отказов предторговой верификации
//! подряд с одной границей 1547.43781834 за 5 с — повторы сгорели впустую). Повтор продажи после отказа предпроверки
//! (QuoteMismatch, не отправлено) уходит только по котировке, у которой худшая цена ОТЛИЧАЕТСЯ от цены отказавшей
//! попытки (признака версии котировки ядра в коде нет — сравнивается худшая цена, как велел интегратор). Ожидание — по
//! существующим тикам монеты ядра (stuck_lag.rs Ticks), без таймера и настройки; счётчик повторов при ожидании не
//! растёт (его поднимает sell_unsent::retry после возврата отсюда).
//! Кто вызывает: core/sell_unsent.rs retry.
//! От чего зависит: core/trade_ops.rs (deal_quote), core/worst.rs (худшая цена — тем же путём, что trade_seen),
//! core/stuck_lag.rs (Ticks).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{Quote, Side};

use super::Core;
use super::deal::Deal;

/// Уходит ли повтор по котировке с худшей ценой `worst`. Принимает: худшую цену отказавшей попытки (None — отказа не
/// было), худшую цену новой котировки. Возвращает: true — цена другая (или отказа не было). Ошибок нет.
pub fn should_send(refused: Option<Decimal>, worst: Decimal) -> bool {
    refused != Some(worst)
}

/// Ждёт котировку продажи сделки с худшей ценой, отличной от `refused`: проверяет сразу, затем на каждом тике монеты.
/// Ошибка котировки — ждём следующего тика. Принимает: ядро, сделку, цену отказа. Возвращает: true — такая котировка
/// есть (можно повторять); false — рассылка тиков закрыта (остановка бота). Ошибок нет.
pub async fn wait_new_worst(core: &Core, deal: &Deal, refused: Decimal) -> bool {
    let mut ticks = super::stuck_lag::Ticks::new(core);
    loop {
        // Решение 770: у сделки с двумя валютами продажи цену сверяют с отказом той же валюты: сменилась валюта — ждать нечего.
        if let Some((w, q)) = worst_now(core, deal).await
            && super::sell_for::same(deal, &q, w).map_or(should_send(Some(refused), w), |same| !same)
        {
            return true;
        }
        if !ticks.next(core, deal, None).await {
            return false;
        }
    }
}

/// Худшая цена ордера продажи по текущей котировке сделки (как trade_seen: стакан котировки биржи — worst_of, DEX —
/// worst_order по средней цене) и сама котировка. Ошибка котировки или стакана — None. Ошибок нет.
async fn worst_now(core: &Core, deal: &Deal) -> Option<(Decimal, Quote)> {
    let (_, q, book) = super::trade_ops::deal_quote(core, deal).await.ok()?;
    let w = match book {
        Some(b) => super::worst::worst_of(&deal.at, &b, Side::Sell, deal.qty).ok()?.price.get(),
        // Решение 770: у DEX худшая цена — в валюте, за которую заплатят по этой котировке, как у ордера.
        None => super::sell_for::worst(core, deal, &q).await?,
    };
    Some((w, q))
}

#[cfg(test)]
#[path = "sell_fresh_tests.rs"]
mod tests;
