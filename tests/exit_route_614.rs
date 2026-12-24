//! Файл: tests/exit_route_614.rs
//! Что делает: решение 614 на Universal Router — ur_remeasure::check и measure ЦЕЛИКОМ на записи узла (tests/data/revert_data_608):
//! SMARS (настоящий налог, пара V2) закрывается, при верной модели — нет; V3 взял не весь вход (М15) — остаток вернулся в
//! кошелёк и налогом не считается. Вызовы бота, вместе с чтениями остатков монеты, сверяются с записью дословно.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec, tests/{exit_replay_common, exit_core_common}. Моков нет: ответы — запись.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod route_common;

use std::sync::atomic::Ordering;

use alloy_primitives::U256;
use buy_bound_common::d;
use exit_core_common::decide;
use exit_replay_common::net;
use rust_decimal::Decimal;

#[tokio::test]
async fn the_router_sale_is_judged_by_the_balances_of_the_same_probe() {
    for (i, (name, model, tax, closed)) in [
        ("smars", "7.6687", "8.8266", true),
        ("smars", "8.8266", "8.8266", false),
        ("partial", "0", "0", false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut n = net(name).await;
        let r = n.req(Some(Decimal::ZERO));
        let min = n.received() + U256::ONE;
        let orig = n.check("минимум", min, &r).await.unwrap().expect("пере-замер начат");
        let (plan, line, _) = n.measure_as(&r, orig, d(model)).await.unwrap();
        assert!(!plan.min_total().is_zero(), "{line}");
        // Ни одного запроса сверх прежних: проба и замер.
        assert_eq!(n.asked.load(Ordering::SeqCst), 2, "{name}");
        let g = n.gap().expect("замер ушёл ядру");
        assert_eq!(g.tax.as_ref().unwrap().real_pct.round_dp(4), d(tax), "{name}");
        let note = decide(&format!("route-{i}"), "0.5", g).await;
        assert_eq!(note.is_some(), closed, "{name}, {model}: {note:?}");
        assert!(note.is_none_or(|t| t.contains("измерен 8.8266%")));
    }
}
