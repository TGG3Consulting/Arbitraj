//! Файл: gateway/sell_band.rs
//! Что делает: решение 521 — нижняя граница цены ПРОДАЖИ биржи («ценовой коридор продажи») в формате ядра, отдельно
//! для лимитного и рыночного ордера. Ядро читает его ТОЛЬКО по нажатию человека (ручные кнопки продажи, core/sell_band*.rs) —
//! вход и расчёт его не читают (SpotPairState.price_band у бирж решения 521 остаётся None). Решение 688: HTX, Gate и Bitget читают свой
//! коридор и сами, но только после отказа биржи по цене (venues/band_sell.rs); до первого ордера проверки нет.
//! Граница бывает двух видов (у каждой биржи — своя, по её документации; ссылка — в адаптере):
//! - абсолютная — число, посчитанное адаптером от опорной цены биржи (последняя сделка × множитель и т. п.);
//! - от лучшего покупателя — доля x: граница = лучший bid × (1 − x); лучший bid ядро берёт из свежего стакана.
//!
//! Строже из двух видов — большая нижняя граница.
//! Кто вызывает: gateway/contract.rs (метод sell_band), адаптеры бирж (venues/*/sell_band.rs), core/sell_band*.rs.
//! От чего зависит: gateway/price_band.rs (PriceBand — по умолчанию из price_band).
//! Настройки: нет (числа — только из ответов API и документации бирж).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::price_band::{PriceBand, tighter_min};

/// Нижние границы цены продажи сейчас. None — с этой стороны границы нет (или биржа её не описывает).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SellBand {
    /// Лимитная продажа: цена ордера не ниже этого числа.
    pub limit_min: Option<Decimal>,
    /// Лимитная продажа: не ниже лучший bid × (1 − доля).
    pub limit_below_best: Option<Decimal>,
    /// Рыночная продажа: исполнение не ниже этого числа.
    pub market_min: Option<Decimal>,
    /// Рыночная продажа: исполнение не ниже лучший bid × (1 − доля).
    pub market_below_best: Option<Decimal>,
    /// Откуда границы — для текста алерта и журнала («HTX mcrtusdt: последняя сделка 0.000082 × slmgt 0.75 …»).
    pub note: String,
}

impl SellBand {
    /// Что делает: коридор продажи из коридора лимитного ордера (решение 392) — путь по умолчанию контракта для бирж,
    /// у которых price_band уже читается (Binance, Bybit, MEXC, XT, Poloniex). Рыночной границы нет (эти биржи её в
    /// price_band не описывают). Принимает: PriceBand. Возвращает: SellBand. Ошибок нет.
    pub fn from_limit(b: PriceBand) -> SellBand {
        SellBand {
            limit_min: b.sell_min,
            note: b.note,
            ..SellBand::default()
        }
    }

    /// Что делает: нижняя граница лимитной продажи при лучшем bid `best` (строже из абсолютной и «от лучшего»).
    /// Принимает: лучший bid (None — стакан пуст: граница «от лучшего» не считается). Возвращает: граница или None.
    /// Ошибок нет.
    pub fn limit_floor(&self, best: Option<Decimal>) -> Option<Decimal> {
        tighter_min(self.limit_min, below(best, self.limit_below_best))
    }

    /// Что делает: нижняя граница исполнения рыночной продажи при лучшем bid `best`. Принимает, возвращает — как
    /// limit_floor. Ошибок нет.
    pub fn market_floor(&self, best: Option<Decimal>) -> Option<Decimal> {
        tighter_min(self.market_min, below(best, self.market_below_best))
    }
}

/// best × (1 − x); результат не больше нуля — границы нет. Ошибок нет.
fn below(best: Option<Decimal>, x: Option<Decimal>) -> Option<Decimal> {
    best.zip(x)
        .map(|(b, x)| b * (Decimal::ONE - x))
        .filter(|v| *v > Decimal::ZERO)
}
