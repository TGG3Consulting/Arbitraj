//! Файл: tests/deep_limit_751.rs
//! Что делает: решение 751 — цена порога для лимита биржи (core/remeasure.rs of_at): у остатка после частичной продажи при пороге 0
//! держатся оба условия — и себестоимость остатка, и итог всей сделки; под порогом больше 0 — только себестоимость остатка.
//! Кто вызывает: cargo test. Стенд — tests/deod_661_common.
mod deod_661_common;

use arb::core::remeasure::{Guard, PROFITABLE, of_at};
use deod_661_common::*;
use rust_decimal::Decimal;

/// Куплено 200 монет за 200, половина продана за 95 (−5); за остаток дают 108 (средняя 1,08, комиссии нет).
#[test]
fn the_rest_keeps_the_result_of_the_whole_deal() {
    big(async {
        let s = stand("751-limit", level("1.08", "1000")).await;
        s.units_known();
        let mut x = deal("751-L", "200", "200");
        x.spent = Decimal::ZERO;
        x.sells = rest("751-S", "100", "100", "95").sells;
        x.proceeds = d("95");
        x.qty = d("100");
        let limit = async |g| of_at(&s.core, &x, d("108"), d("108"), g).await.unwrap().limit.unwrap();
        // Итог сделки ≥ 0 — за остаток не меньше 105, а не его себестоимости 100.
        assert_eq!(limit(PROFITABLE).await, d("1.05"));
        // Порог 20 %: остаток не дешевле 80 % своей себестоимости.
        assert_eq!(limit(Guard::MaxLoss(d("20"))).await, d("0.8"));
        // Итог всей сделки не проходит (даём 102), решено по себестоимости остатка — действует она.
        let low = of_at(&s.core, &x, d("102"), d("102"), PROFITABLE).await.unwrap().limit;
        assert_eq!(low, Some(d("1")));
        // Кнопка и вложенное 0 — цены порога нет.
        assert_eq!(of_at(&s.core, &x, d("108"), d("108"), Guard::Any).await.unwrap().limit, None);
        x.invested = Decimal::ZERO;
        x.sells.clear();
        assert_eq!(of_at(&s.core, &x, d("108"), d("108"), PROFITABLE).await.unwrap().limit, None);
    });
}
