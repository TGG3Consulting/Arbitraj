//! Файл: tests/exit_tax_review_609.rs
//! Что делает: решение 609, правки критики. В12: недостача зачисления закрывает монету только при известной комиссии
//! вывода, и в заметке стоит «по зачислению»; PIG (4.0003 % в модели и пробе, 5 % в сети) закрывается по-прежнему.
//! В13: первый пул с крючком, который может менять дельты, — налог не измерен, действует 248; без такого права — 609.
//! Замер — целиком на записи узла (tests/data/revert_data_608, exit_tax_609), решение — на настоящем ядре.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::venues::bsc_dex::exec, tests/{exit_replay_common, exit_core_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod route_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use arb::core::types::{ExitGap, ExitTax, PoolRef, Remeasure};
use arb::core::{blacklist, exit_gap as core_gap};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::executor::abi::ArbExecutor;
use arb::venues::bsc_dex::exec::executor::call::ExecCall;
use arb::venues::bsc_dex::exec::{exit_gap, exit_tax};
use arb::venues::bsc_dex::pools::{hooks, key::PoolKey};
use buy_bound_common::{d, read};
use exit_core_common::start;
use exit_replay_common::net;
use rust_decimal::Decimal;
use serde_json::Value;

/// Решение ядра по замеру: заметка закрытия или None.
async fn decide(name: &str, g: ExitGap) -> Option<String> {
    let (core, s, _j) = start(name).await;
    let a = g.asset.clone();
    core_gap::on_gap(&core, g).await;
    blacklist::manual(&s, &a, &[]).map(|n| n.unwrap())
}

fn seen(pct: &str, tax_fee_known: bool) -> Option<Remeasure> {
    let (floor, tax_seen_pct) = (Decimal::ZERO, Some(d(pct)));
    Some(Remeasure { floor, tax_seen_pct, tax_fee_known, any_executor: false })
}

/// BELDEX: проба — налог 0 %, цена ушла на 5 %, зачислено на 1 % меньше.
#[tokio::test]
async fn a_shortfall_closes_the_coin_only_when_the_fee_is_known() {
    let mut n = net("bsc").await;
    for known in [false, true] {
        let mut r = n.req(Some(Decimal::ZERO));
        r.remeasure = seen("1", known);
        let min = n.received() + U256::ONE;
        let orig = n.check("минимум", min, &r).await.unwrap().unwrap();
        let (_, line, _) = n.measure(&r, orig).await.unwrap();
        // Расчёт продажи (247) прежний: недостача учтена и при неизвестной комиссии.
        assert!(line.contains("в сети налог 1%"), "{line}");
        let g = n.gap().unwrap();
        let real_pct = if known { Decimal::ONE } else { Decimal::ZERO };
        let tax = ExitTax { model_pct: Decimal::ZERO, real_pct, by_credit: known };
        assert_eq!(g.tax, Some(tax));
        let note = decide(&format!("fee-{known}"), g).await;
        assert_eq!(note.is_some(), known, "{note:?}");
        if let Some(text) = note {
            assert!(text.starts_with("Авто (решение 609)"), "{text}");
            assert!(text.contains("по зачислению 1%") && !text.contains("измерен"), "{text}");
        }
    }
}

/// PIG 09.11: модель и проба — 4.0003 %, в сети 5 %, выход модели 102.101336, реально 101.1307 (решение 247).
#[tokio::test]
async fn pig_is_still_closed_by_the_network_tax() {
    let mut n = net("bsc").await;
    let mut r = n.req(None);
    r.remeasure = seen("5", true);
    let (ctx, stats) = (&n.env.ctx, &n.env.stats);
    let exp = [(d("102.101336"), d("4.0003"))];
    exit_gap::report(ctx, stats, &r, &exp, d("101.038"), Some(d("4.0003"))).await;
    let text = decide("pig", n.gap().unwrap()).await.expect("закрыта");
    assert!(text.contains("по зачислению 5%"), "{text}");
}

fn rows(file: &str) -> Vec<Value> {
    read(&format!("exit_tax_609/{file}.json"))["rows"].as_array().unwrap().clone()
}

/// Вызов исполнителя из записи и события его пробы.
fn sale(row: &Value) -> (ExecCall, Address, CallResult) {
    let at = |k: &str| row[k].as_str().unwrap().parse::<Address>().unwrap();
    let input: alloy_primitives::Bytes = row["calls"][0]["input"].as_str().unwrap().parse().unwrap();
    let c = ArbExecutor::executeCall::abi_decode(&input).unwrap();
    let call = ExecCall {
        executor: at("caller"),
        token_in: c.tokenIn,
        amount_in: c.amountIn,
        token_out: c.tokenOut,
        min_out: c.minOut,
        deadline: c.deadline,
        steps: c.steps,
        first_step_llamma: false,
        native: None,
        gated: vec![],
    };
    (call, at("wallet"), serde_json::from_value(row["answer"][0].clone()).unwrap())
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
        let note = decide(&format!("hook-{i}"), n.gap().unwrap()).await;
        assert_eq!(note.is_some(), want.is_none(), "{name}: {note:?}");
        if let Some(text) = note {
            assert!(text.starts_with("Авто (решение 248)") && text.contains("налог не измерен"), "{text}");
        }
    }
}
