//! Файл: tests/exit_tax_review_609.rs
//! Что делает: решение 609, правки критики. Закрывает только налог ПРОДАЖИ, измеренный пробой: недостача зачисления — налог
//! перевода, другой (SMARS — 10 % и 8.83 %, PIG — 5 % и 4.5002 %, docs/notes/reflection-facts-2026-11-10.md), и при верной модели
//! монету не закрывает. PIG 09.11: у настоящей сделки комиссия вывода не сообщена, модель 4.0003 %, проба дала бы 4.5002 %.
//! В13: первый пул с крючком, который может менять дельты, — налог не измерен, действует 248; без такого права — 609.
//! Замер — целиком на записи узла (tests/data/revert_data_608, exit_tax_609), решение — на настоящем ядре.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::venues::bsc_dex::exec, tests/{exit_replay_common, exit_core_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod route_common;

use alloy_primitives::U256;
use arb::core::types::{ExitGap, ExitTax, PoolRef, Remeasure};
use arb::core::{blacklist, exit_gap as core_gap};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::remeasure::seen_out;
use arb::venues::bsc_dex::exec::{exit_gap, exit_tax};
use arb::venues::bsc_dex::pools::{hooks, key::PoolKey};
use buy_bound_common::{d, read};
use exit_core_common::{sale, start};
use exit_replay_common::net;
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Решение ядра по замеру при допуске `max`: заметка закрытия или None.
async fn decide(name: &str, max: &str, g: ExitGap) -> Option<String> {
    let (core, s, _j) = start(name).await;
    s.set("guard.exit_gap_pct", Scope::Global, Some(json!(max)), "тест").await.unwrap();
    let a = g.asset.clone();
    core_gap::on_gap(&core, g).await;
    blacklist::manual(&s, &a, &[]).map(|n| n.unwrap())
}

/// Условия ядра с недостачей зачисления (налог перевода по решению 247).
fn seen(pct: &str) -> Option<Remeasure> {
    Some(Remeasure { floor: Decimal::ZERO, tax_seen_pct: Some(d(pct)), any_executor: false })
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

fn rows(file: &str) -> Vec<Value> {
    read(&format!("exit_tax_609/{file}.json"))["rows"].as_array().unwrap().clone()
}

#[tokio::test]
async fn a_hook_that_may_change_the_deltas_leaves_the_tax_unmeasured() {
    let mut n = net("bsc").await;
    let hooked = rows("hooked");
    assert_eq!(hooked.len(), 2);
    let plain = rows("sales").into_iter().filter(|r| r["case"] != "SMARS: Universal Router V2");
    let all = hooked.into_iter().map(|r| (r, None)).chain(plain.map(|r| (r, Some(Decimal::ZERO))));
    for (i, (row, want)) in all.enumerate() {
        let (call, wallet, res) = sale(&row);
        let (name, step) = (&row["case"], &call.steps[0]);
        // Менеджеру пришла вся сумма, хотя крючок V4 забрал из него 3 % входа, — по событиям налог был бы 0.
        let who = (wallet, call.executor);
        let zero = exit_tax::pct(&res.logs, call.token_in, who, call.amount_in, &[step.pool]);
        assert_eq!(zero, Some(Decimal::ZERO), "{name}");
        assert_eq!(exit_tax::of_call(&call, wallet, &res.logs), want, "{name}: исполнитель");
        // Universal Router: тот же пул и те же события, права крючка — из ключа пула.
        let key = PoolKey::read(&step.data).unwrap();
        let (coin, out) = (step.tokenIn, step.tokenOut);
        let mut e = route_common::base("uniswap_v3", Some(500), step.pool, coin, out);
        e.pool.reference = PoolRef::Singleton { manager: step.pool, id: key.id() };
        e.pool.hooks = Some(hooks::info(&key));
        let sold = Some(call.amount_in);
        let route = exit_tax::of_route(&n.env.ctx, &[&e], Some(coin), who, sold, &res.logs);
        assert_eq!(route, want, "{name}: роутер");
        // Ядро: не измерен — закрывает разрыв, как в 248; измерен 0 % — это движение цены.
        let mut r = n.req(None);
        r.asset.contract = Some(coin);
        let exp = [(d("100"), Decimal::ZERO)];
        exit_gap::report(&n.env.ctx, &n.env.stats, &r, &exp, d("95"), route).await;
        let note = decide(&format!("hook-{i}"), "0.5", n.gap().unwrap()).await;
        assert_eq!(note.is_some(), want.is_none(), "{name}: {note:?}");
        if let Some(text) = note {
            assert!(text.starts_with("Авто (решение 248)") && text.contains("налог не измерен"), "{text}");
        }
    }
}
