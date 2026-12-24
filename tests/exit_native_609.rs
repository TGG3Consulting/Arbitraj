//! Файл: tests/exit_native_609.rs
//! Что делает: решение 609 (М12) у исполнителя: проба целиком на записи узла (tests/data/exit_sale_614) — нативная монета после
//! отката продажи в перепроверку налогов не ставится, остатки её не читаются, замер для решения 526 остаётся.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec, tests/{exit_sale_common, exit_replay_common, exit_core_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod exit_sale_common;
mod route_common;

use alloy_primitives::Address;
use exit_sale_common::{rows, run};
use rust_decimal::Decimal;

/// М12: у исполнителя нативная монета (адрес = dex.native_wrapped) после отката и замера — ни в перепроверку, ни ядру на
/// закрытие; та же запись при другой обёртке — обычная монета, как раньше. Замер у обеих есть: его читает решение 526.
#[tokio::test]
async fn the_executor_does_not_recheck_the_native_coin() {
    let row = rows().into_iter().find(|r| r["case"] == "v6, вид 19").unwrap();
    for native in [true, false] {
        let coin = row["coin"].as_str().unwrap().parse().unwrap();
        let wrapped = if native { coin } else { Address::repeat_byte(9) };
        let (mut n, e) = run(&row, wrapped, Decimal::ZERO).await;
        assert!(e.message.contains("пере-замер: модель"), "{}", e.message);
        assert!(e.message.contains("[проба 526:"), "{}", e.message);
        let w = n.env.wake.clone();
        for q in [&w.taxes, &w.hooks, &w.quoter, &w.pass] {
            assert_eq!(q.take().0.is_empty(), native, "{native}");
        }
        assert_eq!(n.gap().is_none(), native, "{native}");
    }
}
