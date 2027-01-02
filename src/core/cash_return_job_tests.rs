//! Файл: core/cash_return_job_tests.rs
//! Что проверяет: решение 770, П7.3, часть 3 — возврат, чьего вывода ещё не просили: пока его проверяли, человек ответил «Перегнано вручную». Отказ до вывода его ответа не меняет
//! (cash_return_job.rs refuse). Без пометки «вывода не просили» (обычное закрытие) — как раньше. Числа составлены.
//! Кто вызывает: cargo test. От чего зависит: closed_flow_tests.rs (ядро), cash_return_twin.rs (lead).

use super::*;
use crate::core::cash_return_state::UsdtReturn;
use crate::core::closed_flow_tests::{deal, selling, stand};
use crate::core::ledger;

/// Часть 100 EUR на mexc закрыта человеком. Валюта не из списка — сам бот такую не шлёт: отказ.
#[tokio::test]
async fn refusal_does_not_undo_the_answer_of_the_person() {
    let mexc = VenueId("mexc".into());
    for asked in [false, true] {
        let (core, _dex) = stand(&format!("job-late-{asked}")).await;
        let mut x = selling("J1");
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

/// То же у прочих отказов до вывода: биржа закрыла вывод по частоте (shut), дойдёт меньше минимума депозита (little), задача оборвалась. Оборвалась уже после просьбы о выводе — деньги могли уйти: тревога.
#[tokio::test]
async fn no_refusal_before_the_withdrawal_undoes_the_answer() {
    use crate::core::cash_return_drift::Verdict;
    let mexc = VenueId("mexc".into());
    for (i, what) in ["shut", "little", "panic", "panic-late"].into_iter().enumerate() {
        let (core, _dex) = stand(&format!("job-none-{i}")).await;
        let mut x = selling("J2");
        let hand = UsdtReturn::Manual { amount: Decimal::from(100), at: mexc.clone(), to: VenueId("eth_dex".into()), by: "тест".into(), credited: Some(Decimal::from(99)), cur: Some("USDT".into()), no: None };
        (x.usdt_return, x.usdt_return_parts) = (Some(hand.clone()), vec![]);
        ledger::save(&core, &x).await;
        let from = Spot::from(&mexc);
        let lead = crate::core::cash_return_twin::lead(&core, "J2", &from);
        assert!(lead.is_some());
        let job = Job { deal: "J2".into(), amount: Decimal::from(100), from: from.clone(), to: VenueId("eth_dex".into()), acc: None, pieces: vec![], tag: String::new(), coin: None, cur: Some("USDT".into()), first: First::Nothing, lead, who: Who::Bot };
        match what {
            "shut" => job.refused(&core, "вывод закрыт по частоте").await,
            "little" => assert!(job.refuse(&core, Verdict::Never(None, "меньше минимума депозита".into())).await),
            late => {
                let mut guard = job.guard(&core);
                if late == "panic-late" {
                    guard.now = st::If::Any;
                }
                drop(guard);
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
        }
        let now = deal(&core, "J2").usdt_return.unwrap();
        assert_eq!(now == hand, what != "panic-late", "{what}: {now:?}");
    }
}

/// Пометка «вывода не просили» снята, а база ещё не ответила: задача оборвалась здесь — деньги могли уйти, страховка обязана сказать. Поэтому она меняется вместе с пометкой, а не после записи.
#[tokio::test]
async fn guard_changes_together_with_the_mark() {
    let mexc = VenueId("mexc".into());
    let (core, _dex) = stand("job-mark").await;
    let mut x = selling("J3");
    x.usdt_return = Some(UsdtReturn::Pending { amount: Decimal::from(100), from: mexc.clone(), to: VenueId("eth_dex".into()), cur: Some("USDT".into()), no: None, unasked: true });
    x.usdt_return_parts = vec![];
    ledger::save(&core, &x).await;
    let from = Spot::from(&mexc);
    let lead = crate::core::cash_return_twin::lead(&core, "J3", &from);
    let job = Job { deal: "J3".into(), amount: Decimal::from(100), from, to: VenueId("eth_dex".into()), acc: None, pieces: vec![], tag: String::new(), coin: None, cur: Some("USDT".into()), first: First::Nothing, lead, who: Who::Bot };
    let mut guard = job.guard(&core);
    assert_eq!(guard.now, st::If::Unasked);
    {
        // Один шаг задачи: до ответа базы.
        let mut asked = Box::pin(job.asked(&core, &mut guard));
        assert!(futures_util::poll!(&mut asked).is_pending(), "запись в базу ждут");
    }
    assert!(deal(&core, "J3").usdt_return.unwrap().unasked().is_none(), "пометка снята");
    assert_eq!(guard.now, st::If::Any);
    guard.done = true;
}
