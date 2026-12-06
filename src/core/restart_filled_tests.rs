//! Файл: core/restart_filled_tests.rs
//! Что проверяет: решение 497 (S1, Р17.1 вариант А) — вошедшая продажа, выясненная после перезапуска, засчитывается
//! функцией закрытия живого пути (sell.rs filled) на записанной сделке инцидента 04.12.2026
//! (tests/data/restart_filled_2026-12-04/deal_DOS.json: продажа 1941.51 DOS на bsc_dex вошла, 0x75b5781c…, nonce 7842).
//! Состояние до продажи восстанавливается из записи: шаг Selling, количество = filled_qty продажи, продаж нет; итог —
//! sells[0] записи. Проверяется: продажа в учёте, количество 0, сделка не осталась в продаже. Возврат USDT и итог дня
//! — как настроено в тестовом ядре (настроек нет: возврат не идёт — это не проверяется).
//! Кто вызывает: cargo test.
//! От чего зависит: sell.rs (filled), test_core.rs, deal.rs.

use chrono::Utc;
use rust_decimal::Decimal;

use super::deal::{Deal, Step};
use super::types::TradeResult;

#[tokio::test]
async fn recorded_filled_sale_is_counted() {
    let path = std::env::temp_dir().join(format!(
        "arb-restart-filled-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let raw = std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut d: Deal = serde_json::from_str(&raw).unwrap();
    let r: TradeResult = d.sells[0].clone();
    d.step = Step::Selling;
    d.qty = r.filled_qty;
    d.sells.clear();
    super::ledger::save(&core, &d).await;
    super::sell::filled(&core, d, r.clone(), super::restart_resolve::AFTER).await;
    let after = super::engine::lk(&core.inner.deals).get("20261204224033805DOS").cloned().unwrap();
    assert_eq!(after.sells.len(), 1);
    assert_eq!(after.sells[0].venue_ref, r.venue_ref);
    assert_eq!(after.qty, Decimal::ZERO);
    assert_ne!(after.step, Step::Selling);
}
