//! Файл: tests/router_ledger_market_path.rs
//! Что делает: решение 580, критика реализации Н7 — сделка CEX ↔ DEX без ноги Ledger не вызывает чтение адаптера и ветку
//! Ledger проверки перед отправкой (exec/solidly_gate.rs fresh_cap): на записанных пулах маршрута BSC
//! (tests/data/routes_2026-10-29, PancakeSwap V2/V3) fresh_cap возвращает Ok(None) в окружении БЕЗ узла — значит, ни
//! одного запроса к узлу (в том числе eth_getCode / ROUTER() адаптера) не было. Нога Ledger (пара SashimiSwap из записи
//! 26 494 988, вид v2_router_ledger_v5) в том же вызове идёт в ветку Ledger: без узла — отказ (чтение адаптера требуется).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, tests/router_ledger_common, arb::venues::bsc_dex::{parts, exec::solidly_gate}. Моков нет.

use arb::venues::bsc_dex::exec::solidly_gate;
use arb::venues::bsc_dex::parts::Parts;

mod route_common;
mod router_ledger_common;
use router_ledger_common as rl;

#[tokio::test]
async fn market_route_without_ledger_leg_makes_no_adapter_read() {
    let p = route_common::parts().await;
    let q = p.quoting();
    let market = q.reg.all();
    assert!(!market.is_empty());
    let legs: Vec<_> = market.iter().collect();
    assert_eq!(solidly_gate::fresh_cap(&q, &legs).await.unwrap(), None);

    let ledger = Parts::new(rl::ctx("n7", "v2_router_ledger_v5").await).quoting();
    let d = rl::registry();
    let e = rl::entry(&d, rl::pool(&d, rl::UNI_WETH), "v2_router_ledger_v5");
    assert!(solidly_gate::fresh_cap(&ledger, &[&e]).await.is_err());
}
