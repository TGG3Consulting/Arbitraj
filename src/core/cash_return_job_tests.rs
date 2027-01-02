//! Файл: core/cash_return_job_tests.rs
//! Что проверяет: решение 770, П7.3, часть 3 — возврат, чьего вывода ещё не просили: пока его проверяли, человек ответил «Перегнано вручную». Отказ до вывода его ответа не меняет
//! (cash_return_job.rs refuse). Без пометки «вывода не просили» (обычное закрытие) — как раньше. Числа составлены.
//! Кто вызывает: cargo test. От чего зависит: closed_flow_tests.rs (ядро), cash_return_twin.rs (lead).

use super::*;
use crate::core::cash_return_state::UsdtReturn;
use crate::core::closed_flow_tests::{deal, selling, stand};
use crate::core::deal::Step;
use crate::core::ledger;

/// Часть 100 EUR на mexc закрыта человеком. Валюта не из списка — сам бот такую не шлёт: отказ.
#[tokio::test]
async fn refusal_does_not_undo_the_answer_of_the_person() {
    let mexc = VenueId("mexc".into());
    for asked in [false, true] {
        let (core, _dex) = stand(&format!("job-late-{asked}")).await;
        let mut x = selling("J1");
        x.step = Step::Closed;
        let hand = UsdtReturn::Manual { amount: Decimal::from(100), at: mexc.clone(), to: VenueId("eth_dex".into()), by: "тест".into(), credited: Some(Decimal::from(99)), cur: Some("EUR".into()), no: None };
        (x.usdt_return, x.usdt_return_parts) = (Some(hand.clone()), vec![]);
        ledger::save(&core, &x).await;
        let from = Spot::from(&mexc);
        let lead = (!asked).then(|| crate::core::cash_return_twin::lead(&core, "J1", &from).unwrap());
        let job = Job { deal: "J1".into(), amount: Decimal::from(100), from, to: VenueId("eth_dex".into()), acc: None, pieces: vec![], tag: String::new(), coin: None, cur: Some("EUR".into()), first: First::Nothing, lead, who: Who::Bot };
        assert!(job.held(&core).await, "валюта не из списка — вывода нет");
        let now = deal(&core, "J1").usdt_return.unwrap();
        assert_eq!(now == hand, !asked, "{now:?}");
    }
}
