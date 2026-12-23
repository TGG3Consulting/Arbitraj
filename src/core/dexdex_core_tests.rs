//! Файл: core/dexdex_core_tests.rs
//! Что проверяет: этап 3 DEX↔DEX (решения 567, 569, 571, 573) на записанных данных:
//! - сделка инцидента 04.12.2026 (tests/data/restart_filled_2026-12-04/deal_DOS.json: bsc_dex, кошелёк сделки, газ
//!   138 540 по 0,1 gwei, чаевые) — копилка выручки: приход идемпотентен по id сделки цикла, ноль не приходит, резерв
//!   обмена и снятие строк только исполненным обменом (proceeds_pot.rs);
//! - записанная транзакция чаевых BSC (tests/data/bsc_fixed_tip_receipt.json: сумма, газ, цена) — худший убыток
//!   транзакции (day_reserve_math.rs worst) равен формуле Л3 в wei; бандл (base_need = 0) — лимит × потолок;
//! - резерв дневного лимита: оценка выше остатка — отказ «не помещается»; снятие по исходу (day_reserve.rs);
//! - пауза ключа цикла (cycle_pause.rs) и счёт откатов по кошельку → пауза кошелька, площадка не на паузе (cycle_errors.rs);
//! - окупаемость обмена (proceeds_quote.rs payback);
//! - сторож: cycle_deal::run / run_signal вызываются только из cycle_watch.rs (Н3, решение 567).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: test_core.rs, proceeds_pot.rs, day_reserve.rs, day_reserve_math.rs, cycle_pause.rs, cycle_errors.rs,
//! proceeds_quote.rs.

use alloy_primitives::U256;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::deal::Deal;
use crate::gateway::cycle_guard::SpendIn;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::settings::value::Scope;

async fn core(tag: &str) -> crate::core::engine::Core {
    let path = std::env::temp_dir().join(format!(
        "arb-dexdex3-{tag}-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    crate::core::test_core::open(&path).await
}

/// Сделка из записи инцидента (сумм прибыли в записи нет: plan_profit_usd — ноль, как restart_filled_tests.rs).
fn dos() -> Deal {
    let raw = std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["plan_profit_usd"] = json!("0");
    serde_json::from_value(v).unwrap()
}

fn hex(v: &serde_json::Value) -> U256 {
    U256::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

#[tokio::test]
async fn pot_credit_is_idempotent_and_spent_only_by_done() {
    let core = core("pot").await;
    let d = dos();
    let q = d.sells[0].filled_qty;
    super::proceeds_pot::credit(&core, &d, q, Decimal::ONE, Decimal::ONE);
    super::proceeds_pot::credit(&core, &d, q, Decimal::ONE, Decimal::ONE);
    let mut other = d.clone();
    other.id.push('z');
    super::proceeds_pot::credit(&core, &other, Decimal::ZERO, Decimal::ZERO, Decimal::ONE);
    let pots = super::proceeds_pot::of_venue(&core, &d.direction.buy_on);
    assert_eq!(pots.len(), 1);
    assert_eq!(pots[0].rows.len(), 1, "повтор и ноль не приходят");
    let id = pots[0].id();
    let w = d.dex_account.clone().unwrap().0;
    let rows = super::proceeds_pot::start(&core, &id, "conv1", q).unwrap();
    assert!(super::proceeds_pot::start(&core, &id, "conv2", q).is_err(), "второй обмен не начинается");
    let base = &d.direction.asset;
    assert_eq!(super::proceeds_pot::reserved(&core, &d.direction.buy_on, &w, base), q);
    super::proceeds_pot::done(&core, &id, "conv1", &[]);
    assert_eq!(super::proceeds_pot::get(&core, &id).unwrap().rows.len(), 1, "не исполнен — копилка цела");
    assert_eq!(super::proceeds_pot::reserved(&core, &d.direction.buy_on, &w, base), Decimal::ZERO);
    super::proceeds_pot::start(&core, &id, "conv3", q).unwrap();
    let spent: Vec<String> = rows.iter().map(|r| r.cycle.clone()).collect();
    super::proceeds_pot::done(&core, &id, "conv3", &spent);
    assert!(super::proceeds_pot::get(&core, &id).unwrap().rows.is_empty());
}

#[test]
fn worst_loss_matches_formula_on_recorded_tip() {
    let raw = std::fs::read_to_string("tests/data/bsc_fixed_tip_receipt.json").unwrap();
    let r: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let price = hex(&r["receipt"]["effectiveGasPrice"]);
    let tip_amount = hex(&r["transaction"]["value"]);
    let tip_gas = hex(&r["receipt"]["gasUsed"]).to::<u64>();
    let d = dos();
    let gas = d.sells[0].chain.as_ref().unwrap().gas_used.unwrap();
    let tip = tip_amount + price * U256::from(tip_gas);
    let base_need = price * U256::from(gas) + tip;
    let x = SpendIn { base_need, extra_payment: U256::ZERO, value: U256::ZERO, tip_cost: Some((tip_amount, tip_gas)), gas, cap: price };
    let b = super::day_reserve::Bounds { native_usd: Decimal::ONE, cancel_cap: price, bump_pct: Decimal::ZERO, fee_usd: Decimal::ZERO, margin_pct: Decimal::ZERO, cancels: true };
    let wei = |x: U256| x.to_string().parse::<Decimal>().unwrap() / Decimal::from(1_000_000_000_000_000_000u64);
    assert_eq!(super::day_reserve::worst(&x, &b), wei(price * U256::from(gas) + tip));
    // Суд Р3: отмена — 21 000 × (1 + запас) газа × потолок цены отмены; дороже исходной — max(газ, отмена) + чаевые.
    let ten = price * U256::from(10u8);
    let b2 = super::day_reserve::Bounds { cancel_cap: ten, margin_pct: Decimal::from(10), ..b.clone() };
    assert_eq!(super::day_reserve::worst(&x, &b2), wei(ten * U256::from(23_100u64) + tip));
    // Решение 585 (Б1): у сети без отмен (eip1559_l1) — только газ исходной и чаевые, потолок отмены не участвует.
    let l1 = super::day_reserve::Bounds { cancels: false, ..b2.clone() };
    assert_eq!(super::day_reserve::worst(&x, &l1), wei(price * U256::from(gas) + tip));
    // Бандл: base_need = 0 — лимит × потолок.
    let bundle = SpendIn { base_need: U256::ZERO, tip_cost: None, ..x };
    assert_eq!(super::day_reserve::worst(&bundle, &b), wei(price * U256::from(gas)));
}

#[tokio::test]
async fn reserve_refuses_above_daily_room_and_frees() {
    let core = core("reserve").await;
    let s = core.inner.deps.settings.clone();
    s.set("risk.max_daily_loss_usd", Scope::Global, Some(json!("1")), "тест").await.unwrap();
    let mut d = dos();
    d.step = crate::core::deal::Step::Selling;
    crate::core::ledger::save(&core, &d).await;
    let pair = super::day_pair::of_direction(&core, &d.direction);
    // Суд Р4: при X > 1 / займе лимит обязателен — понятная причина.
    s.set("risk.max_daily_loss_usd", Scope::Global, None, "тест").await.unwrap();
    assert!(super::day_reserve::required(&core, &pair).unwrap_err().contains("risk.max_daily_loss_usd"));
    s.set("risk.max_daily_loss_usd", Scope::Global, Some(json!("1")), "тест").await.unwrap();
    super::day_reserve::required(&core, &pair).unwrap();
    let e = super::day_reserve::take(&core, &d.id, &pair, Decimal::from(2)).unwrap_err();
    assert!(e.contains(super::day_reserve::NO_ROOM), "{e}");
    super::day_reserve::take(&core, &d.id, &pair, Decimal::new(5, 1)).unwrap();
    assert_eq!(super::day_reserve::held(&core, &d.id), Some(Decimal::new(5, 1)));
    let mut d2 = d.clone();
    d2.id.push('2');
    crate::core::ledger::save(&core, &d2).await;
    let e = super::day_reserve::take(&core, &d2.id, &pair, Decimal::new(6, 1)).unwrap_err();
    assert!(e.contains(super::day_reserve::NO_ROOM), "две сделки в полёте вместе не переходят лимит: {e}");
    super::day_reserve::free(&core, &d.id);
    assert_eq!(super::day_reserve::held(&core, &d.id), None);
}

#[tokio::test]
async fn cycle_pause_and_wallet_errors() {
    let core = core("errors").await;
    let s = core.inner.deps.settings.clone();
    s.set("signal.route_cooldown_s", Scope::Global, Some(json!(60)), "тест").await.unwrap();
    let d = dos();
    let venue = Scope::Venue(d.direction.buy_on.0.clone());
    s.set("risk.max_errors_in_row", venue, Some(json!(2)), "тест").await.unwrap();
    let e = GatewayError::new(ErrorCode::SwapReverted, Some(d.at.clone()), "откат в блоке");
    super::cycle_errors::on_failed(&core, &d, "k1", &e).await;
    assert!(super::cycle_pause::left(&core, "k1").is_some(), "откат — пауза ключа");
    assert!(super::cycle_pause::left(&core, "k2").is_none());
    let w = d.dex_account.clone().unwrap();
    let v = d.direction.buy_on.clone();
    assert_eq!(super::cycle_errors::count(&core, &v, &w.0), 1);
    super::cycle_errors::on_failed(&core, &d, "k1", &e).await;
    let key = super::wallet_pause::key(&core, &v, &w.0);
    let r = crate::core::engine::lk(&core.inner.risk);
    assert!(r.wallet_paused.get(&key).is_some_and(|p| p.why.starts_with(super::cycle_errors::WHY)));
    assert!(!r.venue_paused.contains_key(&v), "площадка не на паузе (С10)");
    drop(r);
    super::cycle_errors::ok(&core, &v, Some(&w));
    assert_eq!(super::cycle_errors::count(&core, &v, &w.0), 0);
}

#[test]
fn convert_payback() {
    let pct = Decimal::from(5);
    assert!(super::proceeds_quote::payback(Decimal::from(2), Decimal::new(1, 1), pct).is_ok());
    assert_eq!(super::proceeds_quote::payback(Decimal::ONE, Decimal::new(1, 1), pct), Err(Decimal::from(2)));
}

#[test]
fn cycle_deal_run_called_only_from_cycle_watch() {
    for e in std::fs::read_dir("src/core").unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if !name.ends_with(".rs") || ["cycle_watch.rs", "cycle_deal.rs", "dexdex_core_tests.rs"].contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        assert!(!text.contains("cycle_deal::run"), "{name} зовёт cycle_deal::run — только cycle_watch.rs (Н3)");
    }
}

/// Решение 585 (Б1): у сети без отмен (dex.gas_mode = eip1559_l1) потолок цены отмены не нужен — 0, граница есть; у
/// модели legacy без потолка — отказ, как раньше.
#[tokio::test]
async fn cancel_cap_not_required_without_cancels() {
    let core = core("cancel-cap-l1").await;
    let s = core.inner.deps.settings.clone();
    for (venue, mode) in [("arb_dex", "eip1559_l1"), ("bsc_dex", "legacy")] {
        s.set("dex.gas_mode", Scope::Venue(venue.into()), Some(json!(mode)), "тест").await.unwrap();
    }
    assert_eq!(super::day_reserve::cancel_cap(&core, "arb_dex").unwrap(), U256::ZERO);
    assert!(!super::day_reserve::bounds(&core, "arb_dex", Decimal::ONE, Decimal::ZERO).unwrap().cancels);
    assert!(super::day_reserve::cancel_cap(&core, "bsc_dex").unwrap_err().contains("send.cancel_max_gas_gwei"));
}
