//! Файл: core/cash_swap/qty.rs
//! Что делает: решение 770, проект 6.3 (п. 3, 4) — объём и цена ордера обмена по стакану: лимит — цена самого глубокого нужного уровня, количество — вниз до шага.
//! Больше денег сделки не уйдёт: у покупки биржа удержит количество × лимит с комиссией, это и есть предел. Глубины мало — ордер на то, что есть.
//! Кто вызывает: send.rs. От чего зависит: core/types (OwnBook, OwnPx), gateway/events.rs (правила пары). Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{OwnBook, OwnPx, Side};
use crate::gateway::events::SpotPairState;

/// Ордер по стакану.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Lot {
    pub qty: Decimal,
    pub px: OwnPx,
}

/// Почему ордера нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Small {
    /// Сумма меньше шага или минимума ордера.
    Money,
    /// Денег хватает, а в стакане — нет.
    Depth,
}

/// Объём и цена. Принимает: стакан, покупаем ли базовую, сколько отдаём, ставку комиссии в отдаваемой валюте (доля), правила пары. Ошибки: Small.
pub(super) fn fit(book: OwnBook<'_>, buy: bool, money: Decimal, rate: Decimal, p: &SpotPairState) -> Result<Lot, Small> {
    let one = Decimal::ONE + rate;
    // Сколько базовой позволяют деньги и правила пары при этой цене.
    let most = |px: Decimal| {
        let by_money = if buy { money.checked_div(px * one) } else { money.checked_div(one) }.unwrap_or_default();
        let cap = |max: Option<Decimal>| max.filter(|x| !x.is_zero());
        let by_sum = cap(p.max_notional).and_then(|max| max.checked_div(px));
        [cap(p.max_qty), by_sum].into_iter().flatten().fold(by_money, Decimal::min)
    };
    let whole = |qty: Decimal, px: OwnPx| {
        let qty = ((qty / p.step_size).floor() * p.step_size).normalize();
        let enough = qty > Decimal::ZERO && p.min_qty.is_none_or(|min| qty >= min) && p.min_notional.is_none_or(|min| qty * px.get() >= min);
        enough.then_some(Lot { qty, px })
    };
    let side = if buy { Side::Buy } else { Side::Sell };
    let best = book.best(side).filter(|px| px.get() > Decimal::ZERO).ok_or(Small::Depth)?;
    if p.step_size <= Decimal::ZERO || whole(most(best.get()), best).is_none() {
        return Err(Small::Money);
    }
    let (mut depth, mut lot) = (Decimal::ZERO, None::<Lot>);
    for (px, qty) in book.levels(side) {
        depth += qty;
        let most = most(px.get());
        // Глубже цена хуже: у покупки на те же деньги выйдет меньше — тогда остаёмся на прежнем уровне.
        if let Some(x) = whole(depth.min(most), px)
            && lot.is_none_or(|had| x.qty > had.qty)
        {
            lot = Some(x);
        }
        if depth >= most {
            break;
        }
    }
    lot.ok_or(Small::Depth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{Asset, Cash, OrderBook, PriceLevel, VenueId};

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn book(bids: &[(&str, &str)], asks: &[(&str, &str)]) -> OrderBook {
        let rows = |all: &[(&str, &str)]| all.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect();
        let asset = Asset { ticker: "USDC".into(), chain: None, contract: None };
        OrderBook { venue: VenueId("gate".into()), asset, bids: rows(bids), asks: rows(asks), exchange_time: None, received_at: chrono::Utc::now(), cash: Cash::Base }
    }

    fn rules(step: &str, min_qty: Option<&str>, min_notional: Option<&str>) -> SpotPairState {
        serde_json::from_value(serde_json::json!({
            "ticker": "USDC", "status": 1, "online": true, "api_buy": true, "api_sell": true, "step_size": step, "min_notional": min_notional, "max_notional": null,
            "min_qty": min_qty, "max_qty": null
        }))
        .unwrap()
    }

    #[test]
    fn sale_takes_the_deepest_needed_level() {
        let b = book(&[("0.9999", "100"), ("0.9998", "150"), ("0.99", "1000")], &[]);
        let (b, r) = (OwnBook::new(&b), rules("0.1", None, Some("5")));
        assert_eq!(fit(b, false, d("200.17"), Decimal::ZERO, &r), Ok(Lot { qty: d("200.1"), px: OwnPx::for_test(d("0.9998")) }));
        assert_eq!(fit(b, false, d("5000"), Decimal::ZERO, &r), Ok(Lot { qty: d("1250"), px: OwnPx::for_test(d("0.99")) }), "глубины мало — сколько есть");
        assert_eq!(fit(b, false, d("5"), Decimal::ZERO, &r), Err(Small::Money), "4.9995 меньше минимума 5");
        assert_eq!(fit(b, false, d("0.09"), Decimal::ZERO, &rules("0.1", None, None)), Err(Small::Money));
    }

    #[test]
    fn purchase_never_costs_more_than_the_money() {
        let b = book(&[], &[("1.0001", "50"), ("1.0002", "50"), ("1.5", "1000")]);
        let (b, r) = (OwnBook::new(&b), rules("0.01", None, None));
        for (money, rate) in [("60", "0"), ("60", "0.001"), ("100.02", "0"), ("300", "0.002")] {
            let lot = fit(b, true, d(money), d(rate), &r).unwrap();
            assert!(lot.qty * lot.px.get() * (Decimal::ONE + d(rate)) <= d(money), "{money} {rate}: {lot:?}");
        }
        // На третьем уровне на 110 вышло бы 73,3 — меньше, чем 100 на втором.
        assert_eq!(fit(b, true, d("110"), Decimal::ZERO, &r), Ok(Lot { qty: d("100"), px: OwnPx::for_test(d("1.0002")) }));
    }

    #[test]
    fn thin_book_is_not_small_money() {
        let (thin, none) = (book(&[("1", "2")], &[]), book(&[], &[]));
        let r = rules("1", Some("5"), None);
        assert_eq!(fit(OwnBook::new(&thin), false, d("100"), Decimal::ZERO, &r), Err(Small::Depth));
        assert_eq!(fit(OwnBook::new(&none), false, d("100"), Decimal::ZERO, &r), Err(Small::Depth));
        assert_eq!(fit(OwnBook::new(&thin), false, d("4"), Decimal::ZERO, &r), Err(Small::Money));
    }
}
