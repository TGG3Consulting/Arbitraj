//! Файл: tests/v4native_617_hook_code.rs
//! Что проверяет: решение 617 — код крючка (check/hook_code.rs) и что от него зависит:
//! 1. чтение с узла: EXTCODEHASH, слот реализации EIP-1967, хеш реализации; слот сменился — факт пробы пула не действует
//!    (exec/executor/pool_pass.rs), допуск при этом узла не касается;
//! 2. quote/hook_code_gate.rs: код не прочитан — продажа пути «биржа → DEX» ждёт; сменился — закрыто всем, кроме продажи монет,
//!    уже лежащих на кошельке, пока влияние крючка не измерено заново.
//!
//! От чего зависит: route_common, v4native_node (локальный узел), v4native_rec, v4native_hooks.

mod route_common;
mod v4native_hooks;
mod v4native_node;
mod v4native_rec;

use std::time::Duration;

use alloy_primitives::{Address, B256, Bytes};

use arb::core::types::{Asset, CheckState, HookImpact, PoolCheck, Side};
use arb::gateway::exit_scope;
use arb::venues::bsc_dex::check::hook_code::{self, Ident, News};
use arb::venues::bsc_dex::ctx::BSC_ID;
use arb::venues::bsc_dex::exec::executor::entry;
use arb::venues::bsc_dex::exec::executor::pool_pass::{self, Fact, State};
use arb::venues::bsc_dex::pools::basin_conf::impl_slot;
use arb::venues::bsc_dex::pools::v4_native_gate::Gate;
use arb::venues::bsc_dex::quote::hook_code_gate;
use v4native_hooks::{bound, idents, open, pool_entry, pools, setup};
use v4native_rec::adr;

/// Слот реализации крючка-прокси сменился на узле: чтение фона видит, факт пробы закрывается без новой пробы.
#[tokio::test]
async fn upgraded_hook_closes_the_pool() {
    let x = Address::repeat_byte(0x63);
    let (p, n) = setup(x).await;
    let was = *idents("ethereum").iter().find(|i| i.proxy()).unwrap();
    let pool = pools("ethereum").into_iter().find(|q| adr(&q.row["hooks"]) == was.hook).unwrap();
    let e = pool_entry(&p, &pool.row);
    // Код крючка и реализации — произвольный: важно, что хеш читается с узла.
    n.code(was.hook, Bytes::from_static(&[0x60, 0x01]));
    n.code(was.implementation, Bytes::from_static(&[0x60, 0x02]));
    n.word(was.hook, impl_slot(), was.implementation.into_word());
    let one = hook_code::read(&p.ctx, &[was.hook], "latest").await.unwrap()[0];
    assert_eq!((one.implementation, one.beacon, one.proxy()), (was.implementation, Address::ZERO, true));
    assert_eq!(one.code, alloy_primitives::keccak256([0x60, 0x01]));
    assert_eq!(one.logic, alloy_primitives::keccak256([0x60, 0x02]));
    hook_code::note(BSC_ID, one);
    let fact = Fact { state: State::Passed, at: chrono::Utc::now(), block: None, hook: bound(one, Duration::ZERO) };
    pool_pass::put(BSC_ID, x, &e.pool.reference, fact);
    assert!(open(&p, &e));
    n.taken();
    assert!(open(&p, &e));
    assert!(n.taken().is_empty(), "допуск узла не касается");
    let next = Address::repeat_byte(0x77);
    n.word(was.hook, impl_slot(), next.into_word());
    let two = hook_code::read(&p.ctx, &[was.hook], "latest").await.unwrap()[0];
    assert_eq!(two.implementation, next);
    assert_eq!(hook_code::note(BSC_ID, two), News::Changed(one));
    assert!(!open(&p, &e));
    assert!(entry::fits(&p.ctx, &e).unwrap_err().contains("код крючка с тех пор сменился"));
}

#[tokio::test]
async fn unread_or_changed_code_waits() {
    let (p, _n) = setup(Address::repeat_byte(0x65)).await;
    let pool = pools("base").into_iter().next().unwrap();
    let mut e = pool_entry(&p, &pool.row);
    // Свой адрес крючка этого теста (снимок отпечатков — один на процесс); флаги и группа — пула записи.
    let hook = Address::repeat_byte(0x5c);
    e.pool.hooks.as_mut().unwrap().address = hook;
    let mut q = p.quoting();
    q.checks = q.checks.for_path_sale(true);
    let sale = |q: &_| hook_code_gate::check(q, &e, Side::Sell, Gate::Ur);
    assert!(sale(&q).unwrap_err().contains("ещё не прочитан"));
    let ident = |code: u8| Ident { hook, code: B256::repeat_byte(code), implementation: Address::ZERO, beacon: Address::ZERO, logic: B256::ZERO };
    assert_eq!(hook_code::note(BSC_ID, ident(1)), News::First);
    assert_eq!(hook_code::note(BSC_ID, ident(1)), News::Same);
    assert!(sale(&q).is_ok());
    assert_eq!(hook_code::note(BSC_ID, ident(2)), News::Changed(ident(1)));
    assert!(sale(&q).unwrap_err().contains("сменился"));
    let buy = |q: &_| hook_code_gate::check(q, &e, Side::Buy, Gate::Cycle);
    assert!(buy(&q).is_err(), "сменился — закрыт и кругу");
    // Событие обновления закрывает сразу, до чтения с узла; прочитанный отпечаток — снова смена.
    hook_code::suspect(BSC_ID, hook, (1, 0));
    assert!(hook_code::get(BSC_ID, hook).unwrap().stale);
    assert_eq!(hook_code::note(BSC_ID, ident(2)), News::Changed(ident(2)));
    assert!(exit_scope::scope(None, async { sale(&q).is_ok() }).await, "монета уже на кошельке — продать можно");
    // Новый замер крючка после смены — открыт.
    let info = e.pool.hooks.clone().unwrap();
    let zero = HookImpact { buy_pct: Default::default(), sell_pct: Default::default(), buy: Default::default(), sell: Default::default(), buy_fail: None, sell_fail: None, refused: Vec::new() };
    let done = PoolCheck {
        venue: p.ctx.venue(),
        family: e.family.id.into(),
        pool: e.pool.reference.clone(),
        asset: Asset { chain: None, ticker: "X".into(), contract: None },
        group: info.group,
        impact: CheckState::Known(zero),
        checked_at: Some(chrono::Utc::now() + chrono::Duration::seconds(1)),
    };
    q.checks.update_pool(&e.pool.reference, |f| f.hook = Some(done));
    assert!(sale(&q).is_ok() && buy(&q).is_ok());
}
