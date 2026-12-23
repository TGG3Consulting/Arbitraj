//! Файл: tests/v4native_584_wake.rs
//! Что проверяет: решение 584 (критик, Д5 и Д6), проход фоновых сверок exec/native_warm.rs round:
//! - проба нативного пула до сверки роутера — отказ; сверка прошла — монеты пула один раз в «Перепроверить» рынка и вселенной,
//!   заявкой (решение 583 М12: цикл налогов берёт её и внутри прохода — take_taxes(false)); узел молчит, прогрев без
//!   изменений, посторонняя настройка — очередь пуста;
//! - вторая DEX с тем же роутером включена позже — её монеты тоже в очередь, хотя код роутера уже сверен;
//! - включение на Ethereum не вызывает у BSC ни чтений исполнителя, ни смены ключа графа.
//!
//! От чего зависит: exec/native_warm.rs, check/recheck.rs, pools/{v4_native_stamp, graph_cache}.rs, v4native_node, route_common.

mod route_common;
mod v4native_node;

use std::collections::HashSet;

use alloy_primitives::Address;
use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::recheck::Recheck;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::exec::native_warm::{Ready, round};
use arb::venues::bsc_dex::pools::graph_cache::graph_settings;
use arb::venues::bsc_dex::pools::v4_native_gate::SWITCH;
use arb::venues::bsc_dex::pools::v4_native_stamp::switched_ids;
use v4native_node::{Node, PERMIT2, build, native, set, setup, switch_on};

const NONE: [String; 0] = [];

fn venue(id: &str) -> Scope {
    Scope::Venue(id.into())
}

/// Заявки очереди налогов — то, что цикл берёт внутри прохода; взятые закрываются, как после пробы.
fn asked(w: &Recheck) -> HashSet<Address> {
    let (coins, _, asks) = w.taxes.take_taxes(false);
    assert_eq!(coins, asks);
    for a in &asks {
        w.taxes.finish(a);
    }
    asks
}

#[tokio::test]
async fn pool_refused_before_the_check_is_probed_again_once() {
    let (p, e, n) = setup("x-584-wake", "uniswap_v4", PERMIT2).await;
    set(&p, "dex.chain", venue("bsc_dex"), json!("bsc")).await;
    p.registry.put(e.clone());
    let u = p.universe();
    u.reg.put(e.clone());
    let coins = HashSet::from([e.pool.token0, e.pool.token1]);
    let mut told = Ready::new();
    assert!(!build(&p, &e).await, "проба до сверки — отказ");
    n.down(true);
    assert!(round(&p, &mut told).await, "узел молчит — повтор");
    assert!(asked(&p.wake).is_empty() && asked(&u.wake).is_empty());
    n.down(false);
    assert!(!round(&p, &mut told).await);
    assert!(build(&p, &e).await);
    assert_eq!((asked(&p.wake), asked(&u.wake)), (coins.clone(), coins.clone()), "сверка прошла — монеты в очереди");
    assert_eq!(p.wake.pass.take().0, coins, "и в пробе пулов через исполнитель");
    n.taken();
    // Прогрев без изменений и после посторонней настройки.
    assert!(!round(&p, &mut told).await);
    set(&p, "smart.max_splits", venue("bsc_dex"), json!(4)).await;
    assert!(!round(&p, &mut told).await);
    assert!(asked(&p.wake).is_empty() && asked(&u.wake).is_empty() && p.wake.pass.take().0.is_empty());
    assert_eq!(n.taken(), NONE);
    // Вторая DEX с тем же роутером: код уже сверен, её пулы до включения были закрыты.
    p.registry.put(native(&p, "x-584-wake2"));
    switch_on(&p, "x-584-wake2", "uniswap_v4", PERMIT2).await;
    assert!(!round(&p, &mut told).await);
    assert_eq!(asked(&p.wake), coins);
    assert_eq!(n.taken(), NONE);
}

#[tokio::test]
async fn ethereum_switch_leaves_bsc_alone() {
    let mut p = route_common::parts().await;
    p.ctx.place = Place { id: "bsc_dex", all: &["bsc_dex", "eth_dex"] };
    let n = Node::start().await;
    n.attach(&p.ctx).await;
    set(&p, "dex.default_chain", Scope::Global, json!("bsc")).await;
    set(&p, "dex.chain", venue("bsc_dex"), json!("bsc")).await;
    set(&p, "dex.chain", venue("eth_dex"), json!("ethereum")).await;
    // Исполнитель кошелька BSC, версия которого не записана.
    route_common::executor(&p, &format!("{:#x}", Address::repeat_byte(0x76))).await;
    let key = graph_settings(&p.ctx);
    let id = "uniswap-v4-ethereum@ethereum";
    set(&p, SWITCH, Scope::Dex(id.into()), json!(true)).await;
    assert_eq!(switched_ids(&p.ctx.for_place("eth_dex")), id);
    assert_eq!(switched_ids(&p.ctx), "");
    let mut told = Ready::new();
    assert!(!round(&p, &mut told).await);
    assert!(told.is_empty());
    assert_eq!(n.taken(), NONE, "BSC: чтений нет");
    assert_eq!(graph_settings(&p.ctx), key, "BSC: ключ графа прежний — сборки нет");
}
