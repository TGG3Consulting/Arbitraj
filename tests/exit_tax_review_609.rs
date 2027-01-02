//! Файл: tests/exit_tax_review_609.rs
//! Что делает: решение 609, правки критики. Закрывает только налог ПРОДАЖИ, измеренный пробой: недостача зачисления — налог
//! перевода, другой (SMARS — 10 % и 8.83 %, PIG — 5 % и 4.5002 %, docs/notes/reflection-facts-2026-11-10.md), и при верной модели
//! монету не закрывает. PIG 09.11: у настоящей сделки комиссия вывода не сообщена, модель 4.0003 %, проба дала бы 4.5002 %.
//! Замер — целиком на записи узла (tests/data/revert_data_608), решение — на настоящем ядре.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::venues::bsc_dex::exec, tests/{exit_replay_common, exit_core_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod route_common;

use alloy_primitives::U256;
use arb::core::types::{ExitTax, Remeasure};
use arb::venues::bsc_dex::exec::executor::remeasure::seen_out;
use arb::venues::bsc_dex::exec::exit_gap;
use buy_bound_common::d;
use exit_core_common::decide;
use exit_replay_common::net;
use rust_decimal::Decimal;
use serde_json::json;

/// Условия ядра с недостачей зачисления (налог перевода по решению 247).
fn seen(pct: &str) -> Option<Remeasure> {
    Some(Remeasure { floor: Decimal::ZERO, tax_seen_pct: Some(d(pct)), any_executor: false, limit: None, shown: false })
}

/// BELDEX: проба — налог 0 %, цена ушла на 5 %, зачислено на 1 % меньше — монета честная.
#[tokio::test]
async fn a_shortfall_of_the_transfer_does_not_close_an_honest_coin() {
    let mut n = net("bsc").await;
    let mut r = n.req(Some(Decimal::ZERO));
    r.remeasure = seen("1");
    let min = n.received() + U256::ONE;
    let orig = n.check("минимум", min, &r).await.unwrap().unwrap();
    let (_, line, _) = n.measure(&r, orig).await.unwrap();
    // Расчёт продажи (247) прежний: недостача учтена.
    assert!(line.contains("в сети налог 1%"), "{line}");
    let g = n.gap().unwrap();
    let zero = Decimal::ZERO;
    assert_eq!(g.tax, Some(ExitTax { model_pct: zero, real_pct: zero }));
    assert_eq!(decide("honest", "0.5", g).await, None);
}

/// (модель, проба, недостача, допуск) → закрыта ли. Граница выхода — с недостачей, как считает решение 247: разрыв больше
/// допуска во всех случаях, решает только налог.
#[tokio::test]
async fn only_the_probed_sale_tax_is_compared_with_the_model() {
    let mut n = net("bsc").await;
    for (i, (model, probe, credit, max, closed)) in [
        ("8.8265", "8.8265", "10", "0.5", false), // SMARS, модель верна: цена ушла
        ("7.6687", "8.8265", "10", "0.5", true),  // SMARS, модель 10.11 занижена
        ("4.5002", "4.5002", "5", "0.5", false),  // PIG, модель верна
        ("4.0003", "4.5002", "5", "0.5", true),   // PIG 09.11
        ("4.0003", "4.5002", "5", "0.9", false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut r = n.req(None);
        r.remeasure = seen(credit);
        let exp = [(d("100"), d(model))];
        let bound = seen_out(&exp, Some(d(credit))).unwrap();
        assert!(d("100") - bound > d(max), "разрыв {bound} больше допуска {max}");
        exit_gap::report(&n.env.ctx, &n.env.stats, &r, &exp, bound, Some(d(probe))).await;
        let note = decide(&format!("tax-{i}"), max, n.gap().unwrap()).await;
        assert_eq!(note.is_some(), closed, "{model}, {probe}, {max}: {note:?}");
        if let Some(text) = note {
            assert!(text.contains(&format!("измерен {probe}%")), "{text}");
        }
    }
}

/// Замер и условия, записанные сборкой с прежними полями, читаются: лишнее поле — не ошибка.
#[test]
fn records_with_the_removed_fields_are_still_read() {
    let tax = json!({"model_pct": "4.0003", "real_pct": "5", "by_credit": true});
    let old: ExitTax = serde_json::from_value(tax).unwrap();
    assert_eq!(old, ExitTax { model_pct: d("4.0003"), real_pct: d("5") });
    let rules = json!({"floor": "0", "tax_seen_pct": "5", "tax_fee_known": true, "any_executor": false});
    assert_eq!(serde_json::from_value::<Remeasure>(rules).unwrap(), seen("5").unwrap());
}
