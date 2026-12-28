//! Файл: tests/core_idle_default_760.rs
//! Что делает: решение 760 — на сервере другой сети (старая база: бот Base, бот Ethereum) монет выключенной сети по
//! умолчанию (BSC) в справочнике и в подписке биржи нет. Записанный справочник сетей BingX 2026-11-21, другая сеть —
//! arbitrum. Случаи: bsc_dex выключена, arb_dex включена — только монеты arbitrum; сделка по монете без сети держит
//! группу BSC; обе включены и включена одна bsc_dex — монеты BSC на месте; обе выключены — как раньше.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (chain, registry_chains, rebuild_build), t489_common. Моков нет.

mod t489_common;

use arb::core::Core;
use arb::core::registry::CoinEntry;
use arb::settings::scope::Scope;
use serde_json::json;
use t489_common::book::{built, cex_set};
use t489_common::deals::{closed_with, hold, part};
use t489_common::{NEW, arb_chain, feed, raw, set, start};

/// Ядро с включённостью площадок DEX и загруженным справочником сетей. Ошибок нет.
async fn core(name: &str, bsc_on: bool, arb_on: bool) -> Core {
    let core = start(name, true, arb_on).await;
    if !bsc_on {
        set(
            &core,
            "venue.enabled",
            Scope::Venue("bsc_dex".into()),
            json!(false),
        )
        .await;
    }
    let raw = raw(&core, NEW);
    feed(&core, NEW, raw);
    core
}

/// Сколько монет без сети и монет arbitrum в списке. Ошибок нет.
fn count(list: &[CoinEntry]) -> (usize, usize) {
    let none = list.iter().filter(|c| c.asset.chain.is_none()).count();
    let arb = list
        .iter()
        .filter(|c| c.asset.chain == Some(arb_chain()))
        .count();
    (none, arb)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_default_network_gives_no_coins() {
    let core = core("idle-default-760", false, true).await;
    let all = built(&core);
    let (none, arb) = count(&all);
    assert_eq!(none, 0, "монет BSC нет");
    assert!(arb > 40, "монеты arbitrum есть: {arb}");
    let sub = cex_set(&all, "bingx");
    assert_eq!(count(&sub).0, 0, "биржа не подписывается на BSC");
    assert!(count(&sub).1 > 40, "подписка биржи на arbitrum есть");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_deal_without_network_keeps_the_group() {
    let core = core("idle-default-760-deal", false, true).await;
    // Продажа на DEX сети BSC держит саму площадку (решение 196); биржа → биржа площадку не держит — держит монета без сети.
    for (id, to) in [("M760D", "bsc_dex"), ("M760C", "mexc")] {
        hold(&core, id, to, None).await;
        assert!(
            count(&built(&core)).0 >= 20,
            "{to}: сделка держит монеты BSC"
        );
        closed_with(&core, id, part("done", to, "bingx")).await;
        assert_eq!(
            count(&built(&core)).0,
            0,
            "{to}: сделка закрыта — монет BSC нет"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enabled_or_only_default_network_stays() {
    let both = core("idle-default-760-both", true, true).await;
    let (none, arb) = count(&built(&both));
    assert!(none >= 20 && arb > 40, "обе включены: {none} и {arb}");
    let one = core("idle-default-760-one", true, false).await;
    let (none, arb) = count(&built(&one));
    assert!(none >= 20 && arb == 0, "только BSC: {none} и {arb}");
    let off = core("idle-default-760-off", false, false).await;
    assert!(count(&built(&off)).0 >= 20, "обе выключены — как раньше");
}
