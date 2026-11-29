//! Файл: core/proceeds_ledger_tests.rs
//! Что проверяет: выручка сделки в единице учёта (proceeds_ledger.rs, решение арбитра 29.11.2026): площадка в USDT
//! (BSC) — proceeds как раньше, частей нет; площадка в USDC без курса конверсии (денежный круг не собран) — сумма ждёт
//! курса, в proceeds её нет (не 1:1), сырая сумма — для возврата (cash); оценённая часть — ledger_of по средней.
//! Пере-замер (remeasure::floor_in) — граница в монете площадки по курсу; курс 1 — прежняя формула.
//! Кто вызывает: cargo test.
//! От чего зависит: proceeds_ledger.rs, remeasure.rs, test_core.rs (ядро на временной SQLite).

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use super::{CashPart, add, cash, has_unpriced, ledger_of, price_pending};
use crate::core::deal::Deal;
use crate::core::engine::wr;
use crate::core::remeasure::{Guard, floor, floor_in};
use crate::core::types::{Asset, Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::value::Scope;

fn deal(buy: &str, sell: &str) -> Deal {
    let d = Direction {
        asset: Asset {
            chain: None,
            ticker: "TKN".into(),
            contract: None,
        },
        buy_on: VenueId(buy.into()),
        sell_on: VenueId(sell.into()),
    };
    Deal::new("t1".into(), d, json!({}), Decimal::ZERO)
}

#[tokio::test]
async fn usdt_venue_unchanged_and_usdc_without_rate_waits() {
    let path = std::env::temp_dir().join(format!(
        "arb-proceeds-ledger-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let s = core.inner.deps.settings.clone();
    for (v, q) in [("bingx", "USDT"), ("bsc_dex", "USDT"), ("base_dex", "USDC")] {
        let at = Scope::Venue(v.into());
        s.set("venue.quote_asset", at, Some(json!(q)), "тест")
            .await
            .unwrap();
    }
    *wr(&core.inner.kinds) = vec![
        (VenueId("bingx".into()), VenueKind::Cex),
        (VenueId("bsc_dex".into()), VenueKind::Dex),
        (VenueId("base_dex".into()), VenueKind::Dex),
    ];
    let raw = Decimal::new(10125, 2);
    // BSC: сумма площадки и есть USDT — как до решения.
    let mut d = deal("bingx", "bsc_dex");
    add(&core, &mut d, &VenueId("bsc_dex".into()), raw).await;
    assert_eq!(d.proceeds, raw);
    assert!(d.cash_parts.is_empty());
    assert_eq!(cash(&d), raw);
    assert!(price_pending(&core, &mut d).await.is_ok());
    // Base в USDC: денежный круг не собран — курса нет, в USDT-итог сумма не попала (не 1:1), сырая — для возврата.
    let base = VenueId("base_dex".into());
    let mut d = deal("bingx", "base_dex");
    add(&core, &mut d, &base, raw).await;
    assert_eq!(d.proceeds, Decimal::ZERO);
    assert!(has_unpriced(&d));
    assert_eq!(cash(&d), raw);
    assert_eq!(ledger_of(&d, &base, raw), None);
    let e = price_pending(&core, &mut d).await.unwrap_err();
    assert!(e.contains("курс USDC→USDT неизвестен"), "{e}");
    assert!(has_unpriced(&d));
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
    }];
    assert_eq!(cash(&d), Decimal::from(110));
    assert_eq!(
        ledger_of(&d, &base, Decimal::from(50)),
        Some(Decimal::new(4995, 2))
    );
    // Площадка без части (в USDT) — сумма как есть.
    assert_eq!(
        ledger_of(&d, &VenueId("bingx".into()), Decimal::from(7)),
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
