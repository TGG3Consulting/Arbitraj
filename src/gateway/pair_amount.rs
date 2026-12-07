//! Файл: gateway/pair_amount.rs.
//! Что делает: общее правило «сумма исполнения ордера — в точности пары» (живой дефект 30.11.2026, сделка
//! 20261130124614370TOSHI: BingX вернул cummulativeQuoteQty "268.87543800000003" при 268.58 × 1.0011 = 268.875438 —
//! шум float биржи; ядро сочло, что дебет превысил предел этапа, и конверсия встала).
//! Почему так можно: лимитный ордер исполняется по ценам, кратным шагу цены пары (tickSize), в количествах, кратных
//! шагу количества (stepSize); сумма исполнения в котируемой = Σ цена × количество, значит точная сумма имеет не больше
//! знаков после запятой, чем у шага цены и шага количества вместе. Округление до этой единицы убирает только шум
//! и не меняет точную сумму (у точной строки — ничего не меняет).
//! Кто вызывает: адаптеры бирж (единица — из своего справочника пар, контракт Venue::quote_unit; BingX — ещё и в
//! order_state.rs до отдачи ядру), ядро денежного круга (core/settlement_effect.rs, core/settlement_target.rs — и для
//! уже записанного итога шага).
//! От чего зависит: только rust_decimal.
//! Настройки: нет (единица — из справочника пар биржи, не число в коде).
use rust_decimal::{Decimal, RoundingStrategy};

/// Предел знаков после запятой у Decimal.
const MAX_DP: u32 = 28;

/// Число знаков после запятой шага (без хвостовых нулей). Ошибок нет.
fn dp(step: &Decimal) -> u32 {
    step.normalize().scale()
}

/// Что делает: единица суммы исполнения в котируемой валюте пары: 10^−(знаков цены + знаков количества).
/// Принимает: шаги цены (tickSize; у XT — и минимум, от которого идёт шаг) и шаги количества (stepSize) из
/// справочника пар; учитывается самый мелкий в каждой группе. Возвращает: единицу; None — нет положительного шага
/// цены или количества, либо знаков больше, чем вмещает Decimal (тогда сумма не округляется). Ошибок нет.
pub fn unit(price: &[Decimal], qty: &[Decimal]) -> Option<Decimal> {
    let first_ok = |v: &[Decimal]| v.first().is_some_and(|s| *s > Decimal::ZERO);
    if !first_ok(price) || !first_ok(qty) {
        return None;
    }
    let p = price.iter().map(dp).max()?;
    let q = qty.iter().map(dp).max()?;
    let total = p.checked_add(q).filter(|n| *n <= MAX_DP)?;
    Some(Decimal::new(1, total))
}

/// Что делает: единица суммы пары по правилам справочника (unit), если символ пары кончается котируемой валютой
/// quote (BTC-USDT, BTCUSDT, btc_usdt — сравнение без регистра и разделителей). Принимает: символ пары из справочника,
/// котируемую валюту запроса, шаг цены, шаг количества. Возвращает: единицу; None — пара другой котируемой или нет шага.
/// Ошибок нет.
pub fn unit_for(symbol: &str, quote: &str, price: &[Decimal], qty: &[Decimal]) -> Option<Decimal> {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .collect()
    };
    let q = clean(quote);
    (!q.is_empty() && clean(symbol).ends_with(&q))
        .then(|| unit(price, qty))
        .flatten()
}

/// Что делает: сумма в точности пары — округление до единицы (unit) к ближайшему. Принимает: сумму, единицу.
/// Возвращает: округлённую сумму; единицы нет — сумму как есть. Ошибок нет.
pub fn to_unit(value: Decimal, unit: Option<Decimal>) -> Decimal {
    match unit {
        Some(u) if u > Decimal::ZERO => value
            .round_dp_with_strategy(u.normalize().scale(), RoundingStrategy::MidpointNearestEven)
            .normalize(),
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    /// Живой ответ BingX USDC-USDT (сделка 20261130124614370TOSHI): tickSize 1e-05, stepSize 0.001 (справочник
    /// tests/data/bingx_2026-11-21/symbols.json) — единица 1e-8; шум float уходит, точная сумма не меняется.
    #[test]
    fn bingx_usdc_noise() {
        let u = unit(&[d("0.00001")], &[d("0.001")]);
        assert_eq!(u, Some(d("0.00000001")));
        assert_eq!(to_unit(d("268.87543800000003"), u), d("268.875438"));
        assert_eq!(to_unit(d("268.875438"), u), d("268.875438"));
        // Живой ответ BingX TRADOOR-USDT 22.11.2026 (tests/data/tradoor_return_2026_11_22/amounts.json): 8.04 × 0.5821.
        let t = unit(&[d("0.0001")], &[d("0.01")]);
        assert_eq!(to_unit(d("4.680083999999999"), t), d("4.680084"));
    }

    #[test]
    fn symbol_quote_and_limits() {
        let p = [d("0.00001")];
        let q = [d("0.001")];
        assert!(unit_for("USDC-USDT", "USDT", &p, &q).is_some());
        assert!(unit_for("usdc_usdt", "USDT", &p, &q).is_some());
        assert!(unit_for("USDCUSDT", "usdt", &p, &q).is_some());
        assert!(unit_for("USDC-USD1", "USDT", &p, &q).is_none());
        assert!(unit(&[Decimal::ZERO], &q).is_none());
        assert!(unit(&[Decimal::new(1, 20)], &[Decimal::new(1, 10)]).is_none());
        assert_eq!(to_unit(d("1.234567"), None), d("1.234567"));
    }
}
