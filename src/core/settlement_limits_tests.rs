//! Файл: core/settlement_limits_tests.rs
//! Что проверяет: дополнение к аудиту ядра Base (28.11.2026) — пределы предпроверки (коридор цены биржи A и B,
//! решение 392; предел продажи по симуляции, решение 380) переносятся в контекст модели денежного круга: заданные
//! коридоры заменяют пустые, незаданные не стирают имеющиеся, предел продажи — меньший из двух.
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_limits.rs (Limits), gateway/price_band.rs (PriceBand).

use rust_decimal::Decimal;

use super::Limits;
use crate::gateway::price_band::PriceBand;

fn band(max: i64, note: &str) -> Option<Box<PriceBand>> {
    Some(Box::new(PriceBand {
        buy_max: Some(Decimal::from(max)),
        note: note.into(),
        ..PriceBand::default()
    }))
}

#[test]
fn bands_and_sell_limit_reach_the_model_context() {
    let lim = Limits {
        band_a: band(2, "A"),
        band_b: None,
        sell_max: Some(Decimal::from(50)),
    };
    // Контекст модели круга: коридоров нет (for_settlement ставит None), предела продажи нет.
    let (mut a, mut b, mut s) = (None, band(9, "B свой"), None);
    lim.apply_to(&mut a, &mut b, &mut s);
    assert_eq!(a, band(2, "A"));
    // Незаданный коридор B пределов не стирает имеющийся.
    assert_eq!(b, band(9, "B свой"));
    assert_eq!(s, Some(Decimal::from(50)));
    // Предел продажи — меньший из двух.
    let mut s2 = Some(Decimal::from(30));
    lim.apply_to(&mut None, &mut None, &mut s2);
    assert_eq!(s2, Some(Decimal::from(30)));
}

#[test]
fn empty_limits_change_nothing() {
    let lim = Limits::default();
    let (mut a, mut b, mut s) = (band(1, "A"), None, Some(Decimal::from(7)));
    lim.apply_to(&mut a, &mut b, &mut s);
    assert_eq!((a, b, s), (band(1, "A"), None, Some(Decimal::from(7))));
}
