//! Файл: core/sieve_side_tests.rs
//! Что проверяет: решение 598 (Г1) — отсев по границе (372) при идущей докупке монеты на записанной сделке SNDKB
//! 24.11.2026 (tests/data/bsc_units_2026_11_24: poloniex → bsc_dex): продажа на DEX — метод не действует (класс «ride»);
//! покупка на DEX, докупка выключена, сделок групп нет или идёт сделка другой монеты — как раньше.
//! Сама разность выше ρ·s на записанных пулах — tests/bsc_dex_bound_ride_598.rs.
//! Кто вызывает: cargo test. От чего зависит: core/sieve_side.rs, coin_ride.rs (board, release), test_core.rs.

use super::*;
use crate::settings::value::Scope;
use serde_json::json;

fn recorded() -> Direction {
    let row: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/data/bsc_units_2026_11_24/deal_entry.json"
    ))
    .unwrap();
    serde_json::from_value(row["direction"].clone()).unwrap()
}

#[tokio::test]
async fn dex_sell_is_not_bounded_while_coin_rides() {
    let path = std::env::temp_dir().join(format!(
        "arb-sieve-side-598-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let d = recorded();
    let s = core.inner.deps.settings.clone();
    s.set("exec.top_up", Scope::Global, Some(json!(true)), "тест")
        .await
        .unwrap();
    assert!(ride(&core, &d, Side::Sell).is_none(), "групп нет");
    let group = Some("первая".to_string());
    super::super::coin_ride::board(&core, &d, "первая", group);
    let (class, why) = ride(&core, &d, Side::Sell).expect("идёт группа той же монеты");
    assert_eq!(class, "ride");
    assert!(why.contains(&d.sell_on.0), "{why}");
    assert!(ride(&core, &d, Side::Buy).is_none(), "покупка — как раньше");
    s.set("exec.top_up", Scope::Global, Some(json!(false)), "тест")
        .await
        .unwrap();
    assert!(ride(&core, &d, Side::Sell).is_none(), "докупка выключена");
}
