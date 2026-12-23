//! Файл: gateway/buy_bound_model.rs
//! Что делает: решение 591 — числа плана покупки DEX и три формулы на них: порог прибыли, наименьший выход монет, прибыль
//! при полученных монетах. Чистые функции; сам признак задачи — gateway/buy_bound.rs.
//!
//! Обозначения: q — монет, p0 — средняя плана, W — граница цены, R — выручка, S — монет к продаже, A — приход на B,
//! ρ — единиц B на единицу A, u — одна минимальная единица перевода (у одинаковых единиц — 0), s — шаг пары B,
//! K — затраты в монете сделки, C₀ — остальные затраты, U — вход USDT, T(U) = max(T_usd, t·U).
//! При недоборе продаётся не меньше S(x) = вниз_до_шага(A − ρ(q − x) − u) и не хуже средней цены плана R / S, поэтому
//! наименьший выход, при котором прибыль ещё не ниже порогов:
//!   S_need = вверх_до_шага((T(U) + U + C₀ + K·W)·S / R); q_min = q − (A − u − S_need) / ρ.
//! (T(U) + U + C₀ + K·W) ≤ R → q_min не больше q: при x = q это сам план.
//! Газ — по плану: цена газа, выросшая к отправке, границей не ловится (docs/DECISIONS.md, решение 591).
//! Кто вызывает: core/buy_bound.rs (строит и ставит границу), gateway/buy_bound.rs, exec/leg_min.rs.
//! От чего зависит: rust_decimal. Настройки: нет.

use rust_decimal::Decimal;

/// Числа плана (см. шапку): fixed — C₀, coin — K, per_a — ρ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Model {
    pub qty: Decimal,
    pub avg: Decimal,
    pub bound: Decimal,
    pub proceeds: Decimal,
    pub sell_qty: Decimal,
    pub arrive: Decimal,
    pub per_a: Decimal,
    pub unit: Decimal,
    pub step: Decimal,
    pub coin: Decimal,
    pub fixed: Decimal,
    pub min_usd: Decimal,
    pub min_pct: Decimal,
}

impl Model {
    /// Порог прибыли T(U) на вложенное `paid`. None — не помещается в число.
    pub fn floor(&self, paid: Decimal) -> Option<Decimal> {
        let pct = paid
            .checked_mul(self.min_pct)?
            .checked_div(Decimal::ONE_HUNDRED)?;
        Some(self.min_usd.max(pct))
    }

    /// Наименьший выход монет, при котором прибыль на входе `paid` не ниже порогов (до округления в wei, не меньше 0).
    /// None — число не помещается, выручки, шага или единиц нет.
    pub fn q_min(&self, paid: Decimal) -> Option<Decimal> {
        if self.step <= Decimal::ZERO {
            return None;
        }
        let need = self
            .floor(paid)?
            .checked_add(paid)?
            .checked_add(self.fixed)?
            .checked_add(self.coin.checked_mul(self.bound)?)?;
        let lots = need
            .checked_mul(self.sell_qty)?
            .checked_div(self.proceeds)?
            .checked_div(self.step)?
            .ceil();
        let mut sell = lots.checked_mul(self.step)?;
        // Деление могло округлить вниз ровно на границу шага — проверка умножением.
        if sell.checked_mul(self.proceeds)? < need.checked_mul(self.sell_qty)? {
            sell = sell.checked_add(self.step)?;
        }
        let spare = self.arrive.checked_sub(self.unit)?.checked_sub(sell)?;
        let out = self.qty.checked_sub(spare.checked_div(self.per_a)?)?;
        let fits = need <= self.proceeds || self.inside(paid)?;
        let out = if fits { out.min(self.qty) } else { out };
        Some(out.max(Decimal::ZERO))
    }

    /// Вход не дороже границы за весь объём: прибыль при x = q проверена умножением (core/buy_bound.rs bound).
    fn inside(&self, paid: Decimal) -> Option<bool> {
        Some(paid <= self.qty.checked_mul(self.bound)?)
    }

    /// Наименьший допустимый выход на входе `paid`: по порогу прибыли (q_min) и по границе цены (paid / W). Деление
    /// округляет в обе стороны: вход ровно q·W дал бы q + 1e-28, а вверх до wei — лишнюю единицу и ложное «цена ушла»;
    /// при входе не дороже границы второе — не больше q (цена при этом не выше W). None — число не помещается.
    pub fn least(&self, paid: Decimal) -> Option<Decimal> {
        let by_price = paid.checked_div(self.bound)?;
        let by_price = if self.inside(paid)? {
            by_price.min(self.qty)
        } else {
            by_price
        };
        Some(self.q_min(paid)?.max(by_price))
    }

    /// Прибыль снизу при полученных `coins` монетах и входе `paid`: выручка по шапке, затраты и запас r плана.
    /// None — монет нет или число не помещается.
    pub fn profit_at(&self, coins: Decimal, paid: Decimal) -> Option<Decimal> {
        if coins <= Decimal::ZERO || self.step <= Decimal::ZERO {
            return None;
        }
        let sell = if coins >= self.qty {
            self.sell_qty
        } else {
            let lost = self.qty.checked_sub(coins)?.checked_mul(self.per_a)?;
            let left = self.arrive.checked_sub(lost)?.checked_sub(self.unit)?;
            let lots = left.max(Decimal::ZERO).checked_div(self.step)?.floor();
            lots.checked_mul(self.step)?.min(self.sell_qty)
        };
        self.proceeds
            .checked_mul(sell)?
            .checked_div(self.sell_qty)?
            .checked_sub(paid)?
            .checked_sub(self.fixed)?
            .checked_sub(self.coin.checked_mul(paid)?.checked_div(coins)?)
    }
}
