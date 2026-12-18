//! Файл: core/sell_band_walk.rs
//! Что делает: решение 521 — проход продажи по уровням покупателей стакана (чистая арифметика, без сети): сколько монет
//! уходит по цене не ниже границы, за сколько (до комиссии биржи), худшая цена, лучший bid. Нужен кнопкам ручной
//! продажи (core/sell_band.rs — проверка лимитной продажи, core/sell_band_cmd.rs — оценка рыночной).
//! Кто вызывает: core/sell_band.rs, core/sell_band_cmd.rs, тесты.
//! От чего зависит: core/types (PriceLevel).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::PriceLevel;

/// Итог прохода.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Walk {
    /// Сколько монет исполнится (по цене не ниже границы).
    pub filled: Decimal,
    /// Выручка в котируемой монете до комиссии биржи.
    pub value: Decimal,
    /// Худшая цена исполненной части (None — ничего не исполнится).
    pub worst: Option<Decimal>,
    /// Цена последнего уровня, нужного на ВСЁ количество без границы (None — стакан пуст): по ней кнопка ставит
    /// худшую цену ордера.
    pub need: Option<Decimal>,
}

impl Walk {
    /// Средняя цена исполненной части (None — ничего). Ошибок нет.
    pub fn avg(&self) -> Option<Decimal> {
        (self.filled > Decimal::ZERO).then(|| self.value / self.filled)
    }
}

/// Что делает: проход по bids (от лучшей цены к худшей). Принимает: уровни, количество, нижнюю границу (None — без
/// границы). Возвращает: Walk. Ошибок нет.
pub fn walk(bids: &[PriceLevel], qty: Decimal, floor: Option<Decimal>) -> Walk {
    let mut w = Walk::default();
    let (mut left, mut all) = (qty, qty);
    for l in bids {
        if all > Decimal::ZERO && l.qty > Decimal::ZERO {
            w.need = Some(l.price);
            all -= all.min(l.qty);
        }
        if left <= Decimal::ZERO || floor.is_some_and(|f| l.price < f) {
            continue;
        }
        let take = left.min(l.qty);
        if take > Decimal::ZERO {
            w.filled += take;
            w.value += take * l.price;
            w.worst = Some(l.price);
            left -= take;
        }
    }
    w
}

/// Лучший bid (первый уровень с количеством больше нуля). Ошибок нет.
pub fn best(bids: &[PriceLevel]) -> Option<Decimal> {
    bids.iter().find(|l| l.qty > Decimal::ZERO).map(|l| l.price)
}

/// Убыток в процентах к лучшей цене (для «Продать» в «Балансах» — сделки нет): (лучший − средняя) / лучший × 100.
/// Ошибок нет (лучшего нет или средней нет — None).
pub fn below_best_pct(best: Option<Decimal>, avg: Option<Decimal>) -> Option<Decimal> {
    let (b, a) = (best?, avg?);
    (b > Decimal::ZERO).then(|| (b - a) / b * Decimal::ONE_HUNDRED)
}
