//! Файл: core/ledger_rate_tests.rs
//! Что проверяет: пересчёт денег площадки в единицу учёта (ledger_rate.rs): площадка в USDT (как BSC) — курс 1 и сумма
//! без изменений, без запросов; площадка в USDC (base_dex) без исполнимой конверсии денежного круга — отказ с причиной
//! «курс USDC→USDT неизвестен» (не 1:1). Сумма нескольких площадок — отказ, если хоть одну не пересчитать.
//! Кто вызывает: cargo test.
//! От чего зависит: ledger_rate.rs, test_core.rs (ядро на временной SQLite).

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use super::{rate, sum, to_ledger};
use crate::core::engine::wr;
use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::settings::value::Scope;

#[tokio::test]
async fn usdt_venue_is_identity_and_usdc_without_conversion_is_refused() {
    let path = std::env::temp_dir().join(format!(
        "arb-ledger-rate-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let s = core.inner.deps.settings.clone();
    for (v, q) in [("bingx", "USDT"), ("bsc_dex", "USDT"), ("base_dex", "USDC")] {
        s.set(
            "venue.quote_asset",
            Scope::Venue(v.into()),
            Some(json!(q)),
            "тест",
        )
        .await
        .unwrap();
    }
    *wr(&core.inner.kinds) = vec![
        (VenueId("bingx".into()), VenueKind::Cex),
        (VenueId("bsc_dex".into()), VenueKind::Dex),
        (VenueId("base_dex".into()), VenueKind::Dex),
    ];
    let bsc = VenueId("bsc_dex".into());
    let base = VenueId("base_dex".into());
    let bingx = VenueId("bingx".into());
    let amount = Decimal::new(12345, 2);
    // BSC: одна монета у всех — сумма как есть (поведение не меняется), в том числе отрицательная и нулевая.
    assert_eq!(rate(&core, &bsc, amount).await.unwrap(), Decimal::ONE);
    assert_eq!(to_ledger(&core, &bsc, amount).await.unwrap(), amount);
    assert_eq!(to_ledger(&core, &bsc, -amount).await.unwrap(), -amount);
    assert_eq!(
        sum(&core, &[(bsc.clone(), amount), (bingx.clone(), amount)])
            .await
            .unwrap(),
        amount * Decimal::from(2)
    );
    // Base в USDC: денежный круг не собран (нет dex.settlement_contract) — курса нет, не 1:1.
    let e = to_ledger(&core, &base, amount).await.unwrap_err();
    assert!(e.starts_with("курс USDC→USDT неизвестен"), "{e}");
    let e = sum(&core, &[(bingx, amount), (base.clone(), amount)])
        .await
        .unwrap_err();
    assert!(e.starts_with("курс USDC→USDT неизвестен"), "{e}");
    // Ноль не требует курса.
    assert_eq!(
        to_ledger(&core, &base, Decimal::ZERO).await.unwrap(),
        Decimal::ZERO
    );
}
