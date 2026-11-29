//! Файл: tests/bsc_dex_unban.rs
//! Что делает: аудит settle-node п. 9 — запрет пула проверкой «кто меняет» (directory/mod.rs ban) снимается
//! (Directory::unban): снимок горячего пути (banned) и Snap.banned очищаются, повторное снятие — ничего; снова
//! запрещён — снова «впервые» (одна запись журнала на каждый запрет). Адрес пула — CAKE/USDT PancakeSwap V3 из записи
//! маршрутов (tests/route_common). Сеть не нужна.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::directory, tests/native_common (адрес пула — CAKE_USDT_PCS tests/route_common).

mod native_common;

use alloy_primitives::address;
use arb::core::types::PoolRef;

#[tokio::test]
async fn ban_is_lifted_by_recheck() {
    let ctx = native_common::ctx("unban").await;
    let r = PoolRef::Contract(address!("0x7f51c8aaa6b0599abd16674e2b17fec7a9f674a1"));
    assert!(ctx.index.ban(&r, "событие обмена — от другого пула"));
    assert!(ctx.index.banned(&r).is_some());
    assert!(ctx.index.with(|s| s.banned.contains_key(&r.site())));
    assert!(ctx.index.unban(&r));
    assert!(ctx.index.banned(&r).is_none());
    assert!(!ctx.index.with(|s| s.banned.contains_key(&r.site())));
    assert!(!ctx.index.unban(&r), "запрета нет — снимать нечего");
    assert!(ctx.index.ban(&r, "снова"), "новый запрет — снова впервые");
}
