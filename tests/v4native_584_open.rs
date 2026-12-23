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

use alloy_primitives::aliases::I24;
use alloy_primitives::{Address, U256};
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::chain::Step;
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::exec::{chain_native, native_warm, ur};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native_gate::{self as gate, Gate};
use arb::venues::bsc_dex::pools::v4_native_stamp;
use v4native_node::{Node, net_code};

const ROUTER: &str = "0x1906c1d672b88cd1b9ac7593301ca990f94eae07";
const PERMIT2: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
const WBNB: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";

/// Нативный пул Uniswap V4 DEX `id` (ключ (0x0, USDT), обёртка площадки).
fn native(base: &Entry, id: &'static str) -> Entry {
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::ZERO,
        currency1: route_common::USDT,
        fee: 500,
        tick_spacing: I24::try_from(10i32).unwrap(),
        hooks: Address::ZERO,
    });
    let mut e = base.clone();
    e.family = families::make(id, "uniswap_v4").unwrap();
    e.pool.reference = PoolRef::Singleton { manager: Address::repeat_byte(0x4e), id: key.id() };
    (e.pool.token0, e.pool.token1) = (WBNB.parse().unwrap(), route_common::USDT);
    e.key = Some(key);
    e
}

/// Окружение: узел с кодом роутера, DEX `id` вида `kind` с настройками записи, включатель «да».
async fn setup(id: &'static str, kind: &str, permit2: &str) -> (Parts, Entry, Node) {
    let p = route_common::parts().await;
    let n = Node::start().await;
    n.code(ROUTER.parse().unwrap(), net_code("ur_uniswap"));
    n.attach(&p.ctx).await;
    let (v, d) = (Scope::Venue("bsc_dex".into()), Scope::Dex(id.into()));
    for (k, sc, x) in [
        ("dex.native_wrapped", &v, json!(WBNB)),
        ("dex.kind", &d, json!(kind)),
        ("dex.universal_router", &d, json!(ROUTER)),
        ("dex.permit2", &d, json!(permit2)),
        (gate::SWITCH, &d, json!(true)),
    ] {
        p.ctx.settings.set(k, sc.clone(), Some(x), "тест").await.unwrap();
    }
    let base = p.quoting().reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let e = native(&base, id);
    (p, e, n)
}

/// Сборка команд сделки — построены ли; узла не касается.
async fn build(p: &Parts, e: &Entry) -> bool {
    let q = p.quoting();
    let order = Order { token_in: e.pool.token0, token_out: e.pool.token1, amount_in: U256::from(10u64), min_out: U256::from(1u8) };
    let s = Step { entry: e.clone(), order, from_wallet: true, to_wallet: true };
    let t = (ROUTER.parse().unwrap(), PERMIT2.parse().unwrap());
    chain_native::commands(&q.ctx, &s, ur::Format::Uniswap20, Address::repeat_byte(0xa1), t).await.is_ok()
}

async fn set(p: &Parts, k: &str, sc: Scope, x: serde_json::Value) {
    p.ctx.settings.set(k, sc, Some(x), "тест").await.unwrap();
}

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
}

#[tokio::test]
async fn gate_stays_closed_when_binding_differs() {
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
