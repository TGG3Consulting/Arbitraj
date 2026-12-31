//! Файл: core/proceeds_ledger_tests.rs
//! Что проверяет: выручка сделки (proceeds_ledger.rs): решение 516 — сумма площадки в её валюте, без курса и частей (BSC
//! и Base одинаково); старая запись с частью в USDC (решение арбитра 29.11.2026) читается — cash, ledger_of; старая
//! сумма, ждавшая курса, курса не получит (price_pending — ошибка с причиной).
//! Пере-замер (remeasure::floor_in) — граница в монете площадки по курсу; курс 1 — прежняя формула.
//! Кто вызывает: cargo test.
//! От чего зависит: proceeds_ledger.rs, remeasure.rs, test_core.rs (ядро на временной SQLite).

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use super::{CashPart, add, cash, has_unpriced, ledger_of, price_pending};
use crate::core::deal::Deal;
use crate::core::remeasure::{Guard, floor, floor_in};
use crate::core::types::{Asset, Cash, Direction, VenueId};

fn deal(buy: &str, sell: &str) -> Deal {
    let d = Direction {
        asset: Asset {
            chain: None,
            ticker: "TKN".into(),
            contract: None,
        },
        buy_on: VenueId(buy.into()),
        sell_on: VenueId(sell.into()),
        buy_cash: crate::core::types::Cash::Base,
        sell_cash: crate::core::types::Cash::Base,
    };
    Deal::new("t1".into(), d, json!({}), Decimal::ZERO)
}

#[tokio::test]
async fn proceeds_in_venue_currency_without_rate() {
    let path = std::env::temp_dir().join(format!(
        "arb-proceeds-ledger-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let raw = Decimal::new(10125, 2);
    // BSC и Base одинаково (решение 516): сумма площадки — в её валюте, частей и курса нет.
    for v in ["bsc_dex", "base_dex"] {
        let mut d = deal("bingx", v);
        add(&core, &mut d, &VenueId(v.into()), &Cash::Base, raw).await;
        assert_eq!(d.proceeds, raw);
        assert!(d.cash_parts.is_empty());
        assert_eq!(cash(&d), Ok(raw));
        assert!(!has_unpriced(&d));
        assert!(price_pending(&d).is_ok());
    }
}

#[test]
fn priced_part_counts_in_ledger_and_cash_keeps_raw() {
    let base = VenueId("base_dex".into());
    let mut d = deal("bingx", "base_dex");
    // Часть по курсу 0.999: 100 USDC → 99.9 USDT в итоге; ещё 10 USDC ждут курса.
    d.proceeds = Decimal::new(999, 1);
    d.cash_parts = vec![CashPart {
        venue: base.clone(),
        quote: "USDC".into(),
        raw: Decimal::from(110),
        ledger: Decimal::new(999, 1),
        unpriced: Decimal::from(10),
        gone: Decimal::ZERO,
    }];
    // Старая запись: 10 USDC ждали курса USDC↔USDT — курса больше нет, закрытие останавливается с причиной.
    assert!(has_unpriced(&d));
    let e = price_pending(&d).unwrap_err();
    assert!(e.contains("курса USDC↔USDT нет"), "{e}");
    assert_eq!(cash(&d), Ok(Decimal::from(110)));
    assert_eq!(
        ledger_of(&d, &base, None, Decimal::from(50)),
        Some(Decimal::new(4995, 2))
    );
    // Площадка без части (в USDT) — сумма как есть.
    assert_eq!(
        ledger_of(&d, &VenueId("bingx".into()), None, Decimal::from(7)),
        Some(Decimal::from(7))
    );
}

#[test]
fn remeasure_floor_in_venue_unit() {
    let mut d = deal("bingx", "base_dex");
    d.invested = Decimal::from(100);
    let (value, gross) = (Decimal::from(99), Decimal::from(101));
    let g = Guard::MaxLoss(Decimal::ZERO);
    // Курс 1 — прежняя формула.
    assert_eq!(
        floor_in(&d, value, gross, g, Decimal::ONE),
        floor(&d, value, gross, g)
    );
    // v_min = 100; не хватает 1 USDT; при курсе 0.5 нужно на 2 монеты площадки больше gross.
    assert_eq!(
        floor_in(&d, value, gross, g, Decimal::new(5, 1)),
        Some(Decimal::from(103))
    );
    assert_eq!(floor_in(&d, value, gross, g, Decimal::ZERO), None);
}
