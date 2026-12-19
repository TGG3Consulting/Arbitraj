//! Файл: tests/v4native_584_gate.rs
//! Что проверяет: решение 584, часть 1 — ворота нативного Uniswap V4 (pools/v4_native_gate.rs) и допуск select с воротами
//! (quote/select_gate.rs) на записи маршрута routes_2026-10-29 (route_common::parts): пул записи WBNB/USDT как пул
//! Uniswap V4 с ключом currency0 = 0 (как tests/bsc_dex_executor_v3.rs registry_entry_becomes_singleton_step).
//! - И2: dex.v4_native_exec не задана — все ворота «нет», причина — прежний текст v4_native::refusal (как в 583);
//!   обычный пул — ворота «да» всегда (И1);
//! - S = да: записи З3 в сборке нет (G_rec нет), исполнителя v7 нет — ворота всё равно «нет», причина называет S;
//! - select: ворота ПОСЛЕ тела — причина тела прежняя, нативный пул с телом «да» получает причину ворот;
//! - ключ графа (graph_settings) без S — прежний (пусто в строке ворот), с S — меняется.
//!
//! Что ждёт записи: З3 (принятый UR — ворота ur «да»), З7 (класс 19N у v7 — ворота exec / cycle / graph «да») — тесты
//! добавляются с записями (tests/data/v4_native_ur_*, executor_v7_live_*).
//! От чего зависит: pools/{v4_native, v4_native_gate, v4_native_ur, graph_cache}.rs, quote/select.rs.

mod route_common;

use alloy_primitives::Address;
use alloy_primitives::aliases::I24;
use serde_json::json;

use arb::core::types::{PoolRef, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native_gate::{self as gate, Gate};
use arb::venues::bsc_dex::pools::{graph_cache, v4_native, v4_native_stamp, v4_native_ur};
use arb::venues::bsc_dex::quote::select;

const GATES: [Gate; 4] = [Gate::Ur, Gate::Exec, Gate::Cycle, Gate::Graph];

/// Пул записи WBNB/USDT как пул Uniswap V4 DEX `id` с ключом (0x0, USDT) — нативный (v4_native::is_native).
fn native(base: &Entry, id: &'static str) -> Entry {
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::ZERO,
        currency1: route_common::USDT,
        fee: 3000,
        tick_spacing: I24::try_from(60i32).unwrap(),
        hooks: Address::ZERO,
    });
    let mut e = base.clone();
    e.family = families::make(id, "uniswap_v4").unwrap();
    e.pool.reference = PoolRef::Singleton {
        manager: Address::repeat_byte(0x4e),
        id: key.id(),
    };
    e.key = Some(key);
    e
}

#[tokio::test]
async fn gates_closed_without_switch_and_records() {
    let p = route_common::parts().await;
    let q = p.quoting();
    let base = q.reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let n = native(&base, "x-584-v4");
    assert!(v4_native::is_native(&n));
    // И1: обычный пул — ворота «да» всегда.
    for g in GATES {
        assert!(gate::allows(&q.ctx, &base, g), "обычный пул, ворота {g:?}");
    }
    // И2: S не задана — «нет», прежний текст причины.
    assert!(!gate::switched(&q.ctx, &n));
    for g in GATES {
        assert!(!gate::allows(&q.ctx, &n, g), "S не задана, ворота {g:?}");
        assert_eq!(gate::check(&q.ctx, &n, g), Err(v4_native::refusal(&n).unwrap()), "прежний текст");
    }
    // Записи З3 в сборке нет: G_rec не принят ни в одной сети.
    assert!(v4_native_ur::accepted().is_empty());
    assert!(!gate::rec(&q.ctx, &n));
    let stamp = graph_cache::graph_settings(&q.ctx);
    assert_eq!(stamp.last().map(String::as_str), Some(""), "без S строка ворот в ключе графа пуста");
    // S = да: всё равно «нет» — ни UR по записи, ни исполнителя v7; причина называет S.
    p.ctx
        .settings
        .set(gate::SWITCH, Scope::Dex("x-584-v4".into()), Some(json!(true)), "тест")
        .await
        .unwrap();
    let q = p.quoting();
    assert!(gate::switched(&q.ctx, &n));
    for g in GATES {
        let why = gate::check(&q.ctx, &n, g).expect_err("ворота закрыты");
        assert!(why.contains(gate::SWITCH) && why.contains("решение 584"), "{why}");
    }
    assert_ne!(graph_cache::graph_settings(&q.ctx), stamp, "S = да — новый ключ графа");
    assert!(v4_native_stamp::stamp(&q.ctx).starts_with("x-584-v4|"));
}

#[tokio::test]
async fn select_gate_after_body() {
    let p = route_common::parts().await;
    let q = p.quoting();
    let base = q.reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let n = native(&base, "x-584-sel");
    for side in [Side::Buy, Side::Sell] {
        // Обычный пул — прежний итог (ворота не добавляют ничего).
        assert_eq!(
            select::usable(&q, &base, side, 18).map(|u| u.gas),
            select::usable_with(&q, &base, side, 18, None).map(|u| u.gas)
        );
        // Нативный: тело отказало — его причина прежняя; тело пустило — причина ворот.
        let got = select::usable(&q, &n, side, 18).map(|u| u.gas);
        match select::usable_with(&q, &n, side, 18, None) {
            Err(w) => assert_eq!(got, Err(w)),
            Ok(_) => assert_eq!(got, Err(v4_native::refusal(&n).unwrap())),
        }
        assert_eq!(
            select::usable_via(&q, &n, side, 18, Gate::Exec).map(|u| u.gas),
            got,
            "без S ворота исполнителя — те же"
        );
    }
}
