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

use crate::core::deal::{Deal, Step};
use crate::core::types::TradeResult;

#[tokio::test]
async fn recorded_filled_sale_is_counted() {
    let path = std::env::temp_dir().join(format!(
        "arb-restart-filled-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let raw =
        std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut d: Deal = from_record(&raw);
    let r: TradeResult = d.sells[0].clone();
    d.step = Step::Selling;
    d.qty = r.filled_qty;
    d.sells.clear();
    crate::core::ledger::save(&core, &d).await;
    crate::core::sell::filled(&core, d, r.clone(), super::AFTER).await;
    let after = crate::core::engine::lk(&core.inner.deals)
        .get("20261204224033805DOS")
        .cloned()
        .unwrap();
    assert_eq!(after.sells.len(), 1);
    assert_eq!(after.sells[0].venue_ref, r.venue_ref);
    assert_eq!(after.qty, Decimal::ZERO);
    assert_ne!(after.step, Step::Selling);
}

/// Аудит 3A А1 на той же записи (DOS, nonce 7842): пока сделка выясняется, кнопки сделки отказывают «выясняется»;
/// сделка, изменённая во время выяснения (уже не Halted — «Беру на себя»), засчёту не подлежит (fresh = None).
#[tokio::test]
async fn recorded_deal_resolving_blocks_buttons_and_rechecks() {
    let path = std::env::temp_dir().join(format!(
        "arb-restart-block-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let raw =
        std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut d: Deal = from_record(&raw);
    let id = d.id.clone();
    d.step = Step::Halted;
    crate::core::ledger::save(&core, &d).await;
    super::NOW.lock().unwrap().insert(id.clone());
    assert!(super::blocked(&id).unwrap().contains("выясняется"));
    assert!(super::fresh(&core, &id).is_some());
    crate::core::engine::lk(&core.inner.deals)
        .get_mut(&id)
        .unwrap()
        .step = Step::TakenOver;
    assert!(super::fresh(&core, &id).is_none());
    super::done(&id);
    assert!(super::blocked(&id).is_none());
}

/// Сделка из записи. Сумм прибыли в записи нет (правило владельца): обязательное поле plan_profit_usd ставится нулём
/// — тест на него не опирается. Ошибок нет (паника — запись не читается).
fn from_record(raw: &str) -> Deal {
    let mut v: serde_json::Value = serde_json::from_str(raw).unwrap();
    v["plan_profit_usd"] = serde_json::json!("0");
    serde_json::from_value(v).unwrap()
}
