//! Файл: tests/precheck_withdraw_any_514.rs
//! Что делает: решение 514 — строгий режим удержаний вывода (venue.withdraw_hold_mode = any, verdict_any) и разбор
//! истории депозитов BingX (venues::bingx::deposit_hold::parse).
//! - записанная история депозитов MEXC (tests/data/mexc_2026-11-29/deposit_hisrec_usdc_base.json, status 5 — зачислен)
//!   удержаний не даёт — режим any покупку не блокирует;
//! - удержание есть — режим any блокирует даже при свободном с запасом, причина с монетой и суммой (живой случай
//!   BingX 08.12: 100437 при любом незавершённом депозите);
//! - разбор BingX — #[ignore] до записи tests/data/bingx_2026-12-08/deposit_hisrec.json с незавершённым депозитом.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core::precheck_withdraw, arb::venues::{mexc,bingx}::deposit_hold.

use std::str::FromStr;

use arb::core::precheck_withdraw::{verdict, verdict_any};
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

#[test]
fn recorded_mexc_no_hold_any_mode_passes() {
    let t = std::fs::read_to_string("tests/data/mexc_2026-11-29/deposit_hisrec_usdc_base.json")
        .expect("запись deposit/hisrec MEXC");
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    let hold = arb::venues::mexc::deposit_hold::parse(&v).unwrap();
    assert!(hold.is_empty(), "status 5 — не удержание: {hold:?}");
    assert!(verdict_any("mexc", "USDT", Decimal::ZERO, "").is_ok());
}

#[test]
fn any_mode_blocks_on_any_hold() {
    let why =
        "депозит 120 CP не завершён (подтверждений 3/15, нужно для разблокировки 15, сеть BEP20)";
    // Режим amount: свободно 500, удержано 10 — покупка 50 проходит.
    assert!(verdict("bingx", "USDT", d("500"), d("10"), d("50"), why).is_ok());
    // Режим any: то же удержание — покупки с выводом нет, в причине монета и сумма.
    let e = verdict_any("bingx", "USDT", d("10"), why).unwrap_err();
    assert!(
        e.contains("120 CP") && e.contains("10 USDT") && e.contains("any"),
        "{e}"
    );
}

#[test]
#[ignore = "нет записи deposit/hisrec BingX с незавершённым депозитом (tests/data/bingx_2026-12-08/deposit_hisrec.json)"]
fn recorded_bingx_unfinished_deposit_is_hold() {
    let t = std::fs::read_to_string("tests/data/bingx_2026-12-08/deposit_hisrec.json")
        .expect("запись deposit/hisrec BingX");
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    let hold = arb::venues::bingx::deposit_hold::parse(&v).unwrap();
    assert!(
        !hold.is_empty(),
        "в записи должен быть незавершённый депозит"
    );
    for h in &hold.items {
        assert!(h.amount > Decimal::ZERO && !h.asset.is_empty(), "{h:?}");
    }
}
