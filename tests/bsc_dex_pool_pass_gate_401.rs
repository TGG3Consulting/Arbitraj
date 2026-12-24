//! Файл: tests/bsc_dex_pool_pass_gate_401.rs
//! Что делает: решение 401 (t186) — правило допуска шага пула менеджера по факту пробы (вынесено из
//! tests/bsc_dex_pool_pass_401.rs — Н9). Без сети:
//! 1. pool_gate.rs через entry::fits: пул Infinity CL с крючком — не исполним, пока у исполнителя кошелька нет факта;
//!    «прошёл» — исполним (и сборка шага entry::params); «отвергнут» — не исполним и в принятом классе (без крючка); «не
//!    проверено» — как решение 400. Карточка пула (pass_view::details) — строки факта;
//! 2. ревью t186 (Н1): entry::fits_ok (горячий путь) = entry::fits(..).is_ok() на тех же пулах и фактах;
//! 3. решение 617: факт пула с крючком привязан к коду крючка и часам проб (срок и смена кода — tests/hook_617_clock.rs).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: check/{hook_code, pass_clock}.rs, exec/executor/{entry, pass_view, pool_pass}.rs, pools/{families, key,
//! registry}.rs, tests/route_common.

mod route_common;

use alloy_primitives::{Address, B256, U256};
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::hook_code::{self, Ident};
use arb::venues::bsc_dex::check::pass_clock::{Bound, Clock};
use arb::venues::bsc_dex::ctx::BSC_ID;
use arb::venues::bsc_dex::exec::executor::pool_pass::{self, Fact, Kind, State};
use arb::venues::bsc_dex::exec::executor::{entry, pass_view};
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{InfinityPoolKeyData, PoolKey};
use arb::venues::bsc_dex::pools::registry::Entry;

#[tokio::test]
async fn gate_follows_pool_fact() {
    let p = route_common::parts().await;
    let q = p.quoting();
    let base = q
        .reg
        .get(&PoolRef::Contract(route_common::WBNB_USDT_V2))
        .expect("пул записи");
    let (usdt, wbnb) = (route_common::USDT, route_common::WBNB);
    let manager = Address::repeat_byte(0x4e);
    let cl = families::make("x-401-cl", "pancakeswap_infinity_cl").unwrap();
    let key = |hooks: Address| {
        PoolKey::Infinity(InfinityPoolKeyData {
            currency0: usdt,
            currency1: wbnb,
            hooks,
            manager,
            fee: 2500,
            parameters: B256::from(U256::from(10u32 << 16)),
        })
    };
    let entry_of = |k: PoolKey| {
        let mut e = base.clone();
        e.family = cl;
        e.pool.reference = PoolRef::Singleton {
            manager,
            id: k.id(),
        };
        e.key = Some(k);
        e
    };
    let hooked = entry_of(key("0xddc53a1a65d96772076f983fea1b53971d7ca5db"
        .parse()
        .unwrap()));
    let plain = entry_of(key(Address::ZERO));
    p.ctx
        .settings
        .set(
            "dex.vault",
            Scope::Dex("x-401-cl".into()),
            Some(json!(format!("{:#x}", Address::repeat_byte(0x5a)))),
            "тест",
        )
        .await
        .unwrap();
    // Ревью t186 (Н1): горячий путь fits_ok = fits(..).is_ok() — на каждом шаге ниже.
    let check = |e: &Entry| {
        let ok = entry::fits(&q.ctx, e).is_ok();
        assert_eq!(
            entry::fits_ok(&q.ctx, e),
            ok,
            "fits_ok ≠ fits: {}",
            e.family.id
        );
        ok
    };
    let native = entry_of(PoolKey::Infinity(InfinityPoolKeyData {
        currency0: Address::ZERO,
        currency1: wbnb,
        hooks: Address::ZERO,
        manager,
        fee: 2500,
        parameters: B256::from(U256::from(10u32 << 16)),
    }));
    assert!(!check(&native), "нативная валюта в ключе");
    assert!(check(&base), "пул V2 записи");
    // Без исполнителя у кошелька: класс с крючком записью не принят (решение 400), класс без крючка — принят.
    assert!(!check(&hooked));
    assert!(check(&plain));
    // Кошелёк строки «Пробы» с исполнителем v3.
    let x = "0x00000000000000000000000000000000000401a1";
    route_common::executor(&p, x).await;
    let a = p.ctx.settings.accounts();
    let w = a.wallets().into_iter().find(|w| w.name == "тест").unwrap();
    a.set_executor_version(&w.id, x, Some("v3".into()), None, "тест")
        .await
        .unwrap();
    let xa: Address = x.parse().unwrap();
    let why = entry::fits(&q.ctx, &hooked).expect_err("факта нет");
    assert!(why.contains("не проверено"), "{why}");
    assert!(
        pass_view::details(&q.ctx, &hooked)
            .iter()
            .any(|l| l.contains("записью не принят"))
    );
    // Прошёл обе стороны — исполним, шаг строится (котировка и сделка — одно правило).
    // Решение 617: факт пула с крючком действует на том коде крючка, на котором снят, и до своего срока.
    let ident = Ident {
        hook: hooked.key.as_ref().unwrap().hooks(),
        code: B256::repeat_byte(0xc0),
        implementation: Address::ZERO,
        beacon: Address::ZERO,
        logic: B256::ZERO,
    };
    hook_code::note(BSC_ID, ident);
    let clock = Clock { venue: BSC_ID, universe: false };
    clock.every(std::time::Duration::from_secs(3600));
    let fact = |state: State| Fact {
        state,
        at: chrono::Utc::now(),
        block: Some(134171808),
        hook: Some(Bound { clock, ident, at: tokio::time::Instant::now() }),
    };
    pool_pass::put(BSC_ID, xa, &hooked.pool.reference, fact(State::Passed));
    assert_eq!(
        pool_pass::kind(BSC_ID, xa, &hooked.pool.reference),
        Some(Kind::Passed)
    );
    assert!(check(&hooked));
    assert!(entry::params(&q.ctx, &hooked, usdt).is_ok());
    assert!(
        pass_view::details(&q.ctx, &hooked)
            .iter()
            .any(|l| l.contains("проходит обе стороны"))
    );
    // Отвергнут — не исполним; и пул принятого класса тоже.
    let no = State::Rejected {
        why: "покупка: крючок отверг вызов".into(),
        deal: false,
    };
    pool_pass::put(BSC_ID, xa, &hooked.pool.reference, fact(no.clone()));
    let rejected = entry::fits(&q.ctx, &hooked).expect_err("отвергнут");
    assert!(rejected.contains("отвергнут"), "{rejected}");
    assert!(entry::params(&q.ctx, &hooked, usdt).is_err());
    assert!(!check(&hooked));
    pool_pass::put(BSC_ID, xa, &plain.pool.reference, fact(no));
    assert!(!check(&plain));
    // Не проверено — как решение 400.
    let unchecked = State::Unchecked("квотер не ответил".into());
    pool_pass::put(BSC_ID, xa, &plain.pool.reference, fact(unchecked.clone()));
    assert!(check(&plain));
    pool_pass::put(BSC_ID, xa, &hooked.pool.reference, fact(unchecked));
    assert!(!check(&hooked));
}
