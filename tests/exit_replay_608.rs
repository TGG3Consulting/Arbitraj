//! Файл: tests/exit_replay_608.rs
//! Что делает: решения 607–609 — ur_remeasure::check и measure ЦЕЛИКОМ на записанных ответах узлов, которые кладут откат в
//! error.data: BSC на reth (BELDEX, обычная монета) и Ethereum на reth (Ether, WRAP_ETH). Вышедший срок — StaleData,
//! Permit2 — расшифрован, минимум — пере-замер. Ether: разрыв 5 % ядру не уходит, без разрешения повтора нет ни одного
//! запроса замера. Обычная монета: событие уходит, налог по событиям пробы — 0.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec, tests/{exit_replay_common, route_common, buy_bound_common}. Моков нет.

mod buy_bound_common;
mod exit_replay_common;
mod route_common;

use std::sync::atomic::Ordering;

use alloy_primitives::U256;
use arb::core::types::ExitTax;
use arb::gateway::errors::ErrorCode;
use arb::gateway::sell_probe::Bound;
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::bundle_sim;
use arb::venues::bsc_dex::num::to_decimal;
use buy_bound_common::d;
use exit_replay_common::{case, net};
use rust_decimal::Decimal;

const ONE: U256 = U256::ONE;

#[tokio::test]
async fn a_passed_deadline_and_permit2_are_read_from_error_data() {
    for name in ["bsc", "ethereum"] {
        let n = net(name).await;
        let r = n.req(Some(Decimal::ZERO));
        let late = n.check("срок вышел", ONE, &r).await.unwrap_err();
        assert_eq!(late.code, ErrorCode::StaleData, "{name}: {}", late.message);
        assert!(late.message.contains("TransactionDeadlinePassed"), "{name}");
        // Бандл: тот же ответ узла — тот же код.
        let answer = case(&n.v, "срок вышел")["answer"].clone();
        let res: Vec<CallResult> = serde_json::from_value(answer).unwrap();
        let plan = bundle_sim::SimPlan { calls: vec![], values: vec![], main: vec![0], bal: vec![] };
        let e = bundle_sim::collect(&n.env.ctx, &res, &plan, Decimal::ZERO).unwrap_err();
        assert_eq!(e.code, ErrorCode::StaleData, "{name}: {}", e.message);
        for (what, word) in [
            ("Permit2: срок истёк", "Permit2 AllowanceExpired"),
            ("Permit2: мало", "Permit2 InsufficientAllowance"),
        ] {
            let e = n.check(what, ONE, &r).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::NoRoute, "{name}: {}", e.message);
            assert!(e.message.contains(word), "{name}: {}", e.message);
        }
        assert_eq!(n.asked.load(Ordering::SeqCst), 3, "{name}: по одной симуляции на пробу");
    }
}

/// Обычная монета, цена ушла на 5 %: замер уходит ядру с налогом 0; порог решает, повторять ли продажу.
#[tokio::test]
async fn an_ordinary_coin_is_measured_from_the_first_revert_to_the_new_plan() {
    let mut n = net("bsc").await;
    let real = to_decimal(n.received(), 18).unwrap();
    let min = n.received() + ONE;
    // Последние случаи — решение 770: человек согласился на 0,998 от вышедшего, и новый минимум не ниже, хотя допуск дал бы 0,995; согласился на 1,01 — отказ, и в нём метка границы.
    for (floor, least, ok) in [(None, None, false), (Some(real * d("1.01")), None, false), (Some(real * d("0.99")), None, true), (Some(real * d("0.998")), Some(d("0.998")), true), (Some(real * d("1.01")), Some(d("1.01")), false)] {
        let mut r = n.req(floor);
        if let (Some(x), Some(k)) = (&mut r.remeasure, least) {
            (x.limit, x.shown) = (Some(real * k / r.qty), true);
        }
        let orig = n.check("минимум", min, &r).await.unwrap().expect("пере-замер начат");
        assert!(orig.message.contains("V3TooLittleReceived"), "{}", orig.message);
        match n.measure(&r, orig).await {
            Ok((plan, line, bound)) => {
                assert!(ok, "{floor:?}: {line}");
                assert_eq!(bound, real);
                let kept = to_decimal(plan.min_total(), 18).unwrap();
                assert!((kept - real * least.unwrap_or(d("0.995"))).abs() < d("0.000001"), "{kept}");
            }
            Err(e) => {
                assert!(!ok, "{floor:?}: {}", e.message);
                assert_eq!(e.code, ErrorCode::NoRoute);
                assert!(e.message.contains("пере-замер: модель"), "{}", e.message);
                assert_eq!(Bound::parse(&e.message).map(|x| x.bound), least.map(|_| real), "{}", e.message);
            }
        }
        let g = n.gap().expect("замер ушёл ядру");
        assert_eq!(g.real_usdt, real);
        let zero = Decimal::ZERO;
        assert_eq!(g.tax, Some(ExitTax { model_pct: zero, real_pct: zero }));
    }
    assert_eq!(n.asked.load(Ordering::SeqCst), 10);
    assert_eq!(n.env.wake.taxes.take().0.len(), 1, "обычная монета — в перепроверку, как раньше");
}

/// Ether на Ethereum: закрывать нечего — события нет, числа разрыва — в журнале; повтор не разрешён — замера нет.
#[tokio::test]
async fn ether_is_never_reported_for_closing() {
    let mut n = net("ethereum").await;
    let min = n.received() + ONE;
    let e = n.check("минимум", min, &n.req(None)).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::NoRoute);
    assert!(e.message.contains("V3TooLittleReceived"), "{}", e.message);
    assert!(e.message.contains("без пере-замера"), "{}", e.message);
    assert_eq!(n.asked.load(Ordering::SeqCst), 1, "второй симуляции нет");
    let r = n.req(Some(Decimal::ZERO));
    let orig = n.check("минимум", min, &r).await.unwrap().unwrap();
    let (_, line, bound) = n.measure(&r, orig).await.unwrap();
    assert_eq!(Some(bound), to_decimal(n.received(), 6), "{line}");
    assert_eq!(n.gap(), None, "событие закрытия не отправлено");
    let log = n.journal().await;
    assert!(log.contains("(ниже на 5%) — нативная монета сети"), "{log}");
    assert_eq!(n.asked.load(Ordering::SeqCst), 3);
    // Налога у неё нет — внеочередной перепроверки налогов, крючков, квотера и пулов тоже нет (М12).
    let w = &n.env.wake;
    assert!([&w.taxes, &w.hooks, &w.quoter, &w.pass].iter().all(|q| q.take().0.is_empty()));
    assert!(!log.contains("в перепроверку налогов"), "{log}");
}
