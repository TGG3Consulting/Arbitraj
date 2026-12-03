//! Файл: core/settlement_convert_halted_tests.rs
//! Что делает: решение 03.12.2026 (шаг 4, часть 1) — «Ручное управление» конверсии денежного круга удалено: кнопок
//! conv_man / keep_usdc / conv_mkt нет. Остановленная сделка получает прежнюю обычную запись с прежними кнопками — и
//! без отметки (BSC, как было), и со старой отметкой settlement_convert_miss в плане (сделка из старой базы): разбор не
//! падает, запись та же.
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (ядро на временной базе, сделка), settlement_convert_miss.rs (MARK),
//! ledger.rs (finish), manual_feed.rs (записи).

use super::deal::Step;
use super::settlement_close_tests::{core, dec, mandate, open};
use super::settlement_convert_miss::MARK;

/// Кнопки записи остановленной сделки на экране «Ручное управление». Ошибок нет.
async fn halted_codes(with_old_mark: bool) -> Vec<String> {
    let core = core().await;
    let mut deal = open(&core, &mandate());
    deal.qty = dec("3");
    if with_old_mark {
        // Отметка, записанная до удаления «Ручного управления» конверсии (план старой сделки в базе).
        deal.plan[MARK] =
            serde_json::json!({"usdc": "21", "limit": "0.99", "why": "IOC", "market_n": 1});
    }
    super::ledger::finish(&core, &mut deal, Step::Halted, "проверка").await;
    let rec = core
        .manual_records()
        .into_iter()
        .find(|r| r.deal_id == deal.id)
        .unwrap();
    rec.buttons.into_iter().map(|b| b.code).collect()
}

#[tokio::test]
async fn halted_deal_keeps_ordinary_buttons_even_with_old_mark() {
    let ordinary = ["sell_now", "sell_ret", "sold_man"];
    assert_eq!(halted_codes(false).await, ordinary);
    assert_eq!(halted_codes(true).await, ordinary);
}
