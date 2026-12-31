//! Файл: core/cash_return_attempt_tests.rs
//! Что проверяет: захват попытки возврата (cash_return_attempt.rs claim) — опоздавшая команда повтора со старым счётом часть не берёт: состояние, сумма и записи
//! «вывод принят» прежние; со своим счётом — берёт. Функция закрыта для tests/, поэтому тест здесь. Сделка составлена.
//! Кто вызывает: cargo test. От чего зависит: closed_flow_tests.rs (сцена), cash_return_attempt.rs. Настройки: нет.

use rust_decimal::Decimal;

use super::cash_accepted::Accepted;
use super::cash_return_attempt::claim;
use super::cash_return_parts::{Spot, part, put};
use super::cash_return_state::UsdtReturn;
use super::closed_flow_tests::{deal, selling, stand};
use super::deal::Step;
use super::ledger;
use super::stack_depth::on_worker;
use crate::core::types::VenueId;

#[test]
fn late_retry_does_not_take_the_part() {
    on_worker(async {
        let (core, _dex) = stand("claim770").await;
        let v = |x: &str| VenueId(x.into());
        let spot = Spot::from(&v("mexc"));
        let mut d = selling("д770-захват");
        // Как после перезапуска: сделка уже закрыта (сам шаг ставит только ledger::finish).
        let mut closed = serde_json::to_value(&d).unwrap();
        closed["step"] = serde_json::json!(Step::Closed);
        d = serde_json::from_value(closed).unwrap();
        put(&mut d, UsdtReturn::wait_retry(Decimal::ONE_HUNDRED, &spot, v("bingx"), 2, "мало денег".into()));
        d.usdt_accepted.push(Accepted {
            relay: "д770-захватu2".into(),
            from: v("mexc"),
            qty: Decimal::ONE_HUNDRED,
            part: Decimal::ONE_HUNDRED,
            clue: Default::default(),
            checking: false,
            cur: None,
            no: None,
        });
        let (had, accepted) = (part(&d, &spot).cloned(), d.usdt_accepted.clone());
        ledger::save(&core, &d).await;

        for late in [1, 3] {
            assert!(!claim(&core, &d.id, &spot, late).await, "счёт {late}");
            let now = deal(&core, &d.id);
            assert_eq!((part(&now, &spot).cloned(), &now.usdt_accepted), (had.clone(), &accepted), "счёт {late}");
        }
        assert!(claim(&core, &d.id, &spot, 2).await);
        let now = deal(&core, &d.id);
        let p = part(&now, &spot).unwrap();
        assert!(p.moving().is_some() && p.amount() == Decimal::ONE_HUNDRED && now.usdt_accepted.is_empty(), "{p:?}");
        assert!(!claim(&core, &d.id, &spot, 2).await, "часть уже идёт");
    });
}
