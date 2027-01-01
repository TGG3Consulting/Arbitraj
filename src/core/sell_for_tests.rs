//! Файл: core/sell_for_tests.rs
//! Что проверяет: решение 770, П7.2, часть 3 — какие отказы ордера говорят о валюте продажи (sell_for.rs refused) и что остаётся в памяти сделки после исполненного ордера (sold).
//! Кто вызывает: cargo test. От чего зависит: sell_for.rs. Настроек и сети нет.

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::deal_cash::{DealCash, sold_at};
use crate::core::types::{Asset, Direction, VenueId};

use super::*;

/// Куплено на bingx, план — продать на DEX за USDC.
fn deal() -> Deal {
    let coin = |t: &str, n: u8| Asset { ticker: t.into(), chain: None, contract: Some(Address::repeat_byte(n)) };
    let dir = Direction { asset: coin("DOGE", 1), buy_on: VenueId("bingx".into()), sell_on: VenueId("bsc_dex".into()), buy_cash: Cash::Base, sell_cash: Cash::Base };
    let mut x = Deal::new("a1".into(), dir, serde_json::Value::Null, Decimal::ZERO);
    x.at = VenueId("bsc_dex".into());
    x.cash = Some(Box::new(DealCash {
        unit: "USDT".into(),
        buy: "USDC".into(),
        k: vec![],
        main: vec![],
        sell: "USDC".into(),
        dex_out: Some(coin("USDC", 2)),
        back: None,
        goes: None,
        unpriced: Decimal::ZERO,
        closing: None,
        steps: vec![],
        ways: vec![],
    }));
    x
}

fn token() -> Cash {
    Cash::Token(Box::new(("USDC".into(), Address::repeat_byte(2))))
}

/// О валюте говорят только отказ по цене, нет пути и откат пробы. Транзакция ушла, лимит, остановленная очередь, каналы, исход неизвестен — нет.
#[test]
fn only_refusals_of_the_currency_are_remembered() {
    use ErrorCode::*;
    for (code, sent, kept) in [
        (QuoteMismatch, false, true),
        (NoRoute, false, true),
        (SwapReverted, false, true),
        (SwapReverted, true, false),
        (QuoteMismatch, true, false),
        (RateLimited, false, false),
        (QueueHalted, false, false),
        (ChannelRejected, false, false),
        (OutcomeUnknown, false, false),
        (StaleData, false, false),
    ] {
        let mut x = deal();
        let e = OpError { code: Some(code), sent, ..OpError::from("составлено".to_string()) };
        refused(&mut x, &e, Some(Decimal::ONE));
        assert_eq!(!x.sale_for.refused.is_empty(), kept, "{code:?}, ушла: {sent}");
        assert_eq!(x.sale_for.broken(false), kept && code != QuoteMismatch, "{code:?}");
    }
    let mut plain = deal();
    plain.cash.as_mut().unwrap().dex_out = None;
    let e = OpError { code: Some(QuoteMismatch), ..OpError::from("составлено".to_string()) };
    refused(&mut plain, &e, Some(Decimal::ONE));
    assert_eq!(plain.sale_for, SaleFor::default(), "валюта продажи одна — памяти нет");
}

/// Исполнен ордер за валюту сети (нашли и после перезапуска, признака не было): остаток судят за неё же; отказ R помнят, свой — забыт. Исполнен за R — памяти нет.
#[test]
fn filled_order_sets_the_currency_of_the_rest() {
    let mut x = deal();
    let all = vec![Refused { net: false, worst: Some(Decimal::ONE), price: true }, Refused { net: true, worst: Some(Decimal::TWO), price: true }];
    x.sale_for.refused.clone_from(&all);
    sold(&mut x, &Cash::Base);
    assert_eq!((sold_at(&x), &x.sale_for.refused), (Cash::Base, &all[..1].to_vec()));
    sold(&mut x, &token());
    assert_eq!((sold_at(&x), x.sale_for.refused.len()), (token(), 0));
}
