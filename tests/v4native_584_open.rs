//! Файл: tests/v4native_584_open.rs
//! Что проверяет: решение 584 — ворота Universal Router открываются по записи ЗИ3 (BSC, роутер Uniswap 2.0), и только так:
//! - DEX с настройками записи и dex.v4_native_exec = да, код роутера ещё не прочитан — закрыто с причиной, узел не ждём;
//! - фоновый проход (exec/native_warm.rs) прочитал код (локальный узел отвечает кодом из сети — выгрузка
//!   tests/data/v4native_codes_2026-12-23) — команды собираются, ворота Ur / Exec / Graph открыты, ключ графа сменился;
//! - Д4: первая и повторная сделка, сделка после смены посторонней настройки — 0 запросов к узлу;
//! - узел молчит, другой код по адресу, другой роутер, другой Permit2, включатель «нет» — закрыто;
//! - вид Infinity Bin у роутера, чья запись его клеток не несёт, — закрыт.
//!
//! От чего зависит: pools/{v4_native_gate, v4_native_ur, v4_native_stamp}.rs, exec/{chain_native, native_warm}.rs, route_common.

mod route_common;
mod v4native_node;

use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::native_warm;
use arb::venues::bsc_dex::pools::v4_native_gate::{self as gate, Gate};
use arb::venues::bsc_dex::pools::v4_native_stamp;
use v4native_node::{PERMIT2, ROUTER, build, net_code, set, setup};

/// Память кода роутера — на процесс: весь ход одним тестом.
#[tokio::test]
async fn gate_opens_by_record_and_deal_asks_nothing() {
    let id = "x-584-open";
    let (p, e, n) = setup(id, "uniswap_v4", PERMIT2).await;
    let d = || Scope::Dex(id.into());
    // Старт, код не прочитан: закрыто с причиной, сделка узел не ждёт.
    assert!(!gate::allows(&p.ctx, &e, Gate::Ur) && !build(&p, &e).await);
    assert!(gate::refusal(&p.ctx, &e, Gate::Ur).contains("ещё не прочитан"));
    assert_eq!(n.taken(), Vec::<String>::new(), "не готово — без ожидания узла");
    let before = v4_native_stamp::stamp(&p.ctx);
    // Узел молчит — закрыто, проход просит повтор; другой код — закрыто, без повтора; код записи — открыто.
    n.down(true);
    assert!(native_warm::once(&p.ctx).await && !build(&p, &e).await);
    n.down(false);
    n.code(ROUTER.parse().unwrap(), net_code("ur_pancake_infinity"));
    assert!(!native_warm::once(&p.ctx).await && !build(&p, &e).await, "по адресу другой код");
    n.code(ROUTER.parse().unwrap(), net_code("ur_uniswap"));
    assert!(!native_warm::once(&p.ctx).await);
    n.taken();
    // Первая сделка и повторная.
    for deal in ["первая", "повторная"] {
        assert!(build(&p, &e).await, "{deal}");
        for g in [Gate::Ur, Gate::Exec, Gate::Graph] {
            assert!(gate::allows(&p.ctx, &e, g), "ворота {g:?} открыты записью");
        }
        assert_eq!(n.taken(), Vec::<String>::new(), "{deal} сделка: 0 запросов");
    }
    assert!(!gate::ur_closed(&p.ctx, &e.pool.reference));
    assert_ne!(v4_native_stamp::stamp(&p.ctx), before, "ключ графа сменился — граф пересоберётся");
    // Посторонняя настройка: сделка сразу и фон — 0 запросов.
    set(&p, "smart.max_splits", Scope::Venue("bsc_dex".into()), json!(4)).await;
    assert!(build(&p, &e).await && !native_warm::once(&p.ctx).await);
    assert_eq!(n.taken(), Vec::<String>::new(), "посторонняя настройка: 0 запросов");
    // Другой адрес роутера — записи к нему нет; вернули — код уже сверен.
    set(&p, "dex.universal_router", d(), json!("0xd9c500dff816a1da21a48a732d3498bf09dc9aeb")).await;
    assert!(!build(&p, &e).await && !native_warm::once(&p.ctx).await);
    set(&p, "dex.universal_router", d(), json!(ROUTER)).await;
    assert!(build(&p, &e).await);
    set(&p, gate::SWITCH, d(), json!(false)).await;
    assert!(!gate::allows(&p.ctx, &e, Gate::Ur) && !build(&p, &e).await, "включатель «нет»");
    assert_eq!(n.taken(), Vec::<String>::new());
    closed_when_binding_differs().await;
}

/// Привязка записи другая — закрыто. После основного хода, не своим тестом: память «пул → DEX» (v4_native_gate.rs seen)
/// — на процесс, пул тот же, и параллельный тест занимал её своим id DEX.
async fn closed_when_binding_differs() {
    for (id, kind, permit2) in [
        ("x-584-p2", "uniswap_v4", "0x31c2F6fcFf4F8759b3Bd5Bf0e1084A055615c768"),
        ("x-584-kind", "pancakeswap_infinity_bin", PERMIT2),
    ] {
        let (p, e, n) = setup(id, kind, permit2).await;
        assert!(!native_warm::once(&p.ctx).await && !build(&p, &e).await, "{id}");
        assert!(!gate::allows(&p.ctx, &e, Gate::Ur), "{id}");
        assert_eq!(n.taken(), Vec::<String>::new(), "{id}: записи к настройкам нет — читать нечего");
    }
}
