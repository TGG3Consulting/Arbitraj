//! Файл: tests/cex_net_533_refuse.rs
//! Что делает: решение 533 (шаг 8 плана сетей) — новая база, сеть перевода биржа ↔ биржа не определена — отказ с
//! причиной, не молчаливое BSC: монета без сети; перевод без сделки при двух сетях в USDC (Base и Ethereum); валюта
//! бирж — не валюта ни одной сети; биржа без имени своей сети. С монетой сделки — её сеть. Записанные справочники
//! BingX и MEXC 2026-11-21 (помощники — t533_common).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (cex_net, usdt_chain, usdt_return, transfers, net_cash), arb::gateway::own_nets,
//! t533_common. Моков нет.

mod t533_common;

use serde_json::json;

use arb::core::cex_net::Own;
use arb::core::types::Asset;
use arb::core::{net_cash, transfers, usdt_chain, usdt_return};
use arb::gateway::own_nets;
use arb::settings::read::At;
use arb::settings::scope::Scope;
use t533_common::{USDC_BASE, base, core, dir, feed, set, v};

#[tokio::test]
async fn new_base_undefined_network_is_refused_with_reason() {
    let nets = [("venue.base_network", ["BASE", "BASE"])];
    let two = [
        ("base_dex", "base", "USDC"),
        ("eth_dex", "ethereum", "USDC"),
    ];
    let core = core("cexnet-533-refuse", true, "USDC", &nets, &two).await;
    feed(&core, "USDC", Some(&base()));
    // Монета без сети — не молчаливое BSC.
    let e = usdt_chain::of_dir(&core, &dir(None)).unwrap_err();
    assert!(e.contains("у монеты нет сети"), "{e}");
    let cash = Asset {
        chain: None,
        ticker: "USDC".into(),
        contract: Some(USDC_BASE),
    };
    let e = transfers::network(&core, &cash, &v("bingx")).unwrap_err();
    assert!(e.contains("новая база"), "{e}");
    let at = At {
        venue: Some("bingx"),
        coin: None,
    };
    assert!(own_nets::name_of(&core.inner.deps.settings, at, None).is_err());
    // Перевод без сделки: USDC — валюта двух сетей процесса — сеть не выбрать.
    let e = usdt_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap_err();
    assert!(e.contains("у нескольких сетей"), "{e}");
    // С монетой сделки — её сеть.
    let ok = usdt_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Coin(Some(&base())));
    assert_eq!(ok.unwrap().chain, Some(base()));
    // Валюта бирж — не валюта ни одной сети.
    set(
        &core,
        "venue.quote_asset",
        Scope::Venue("bingx".into()),
        json!("USDT"),
    )
    .await;
    set(
        &core,
        "venue.quote_asset",
        Scope::Venue("mexc".into()),
        json!("USDT"),
    )
    .await;
    let e = usdt_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap_err();
    assert!(e.contains("ни у одной сети"), "{e}");
    assert!(net_cash::of_venue(&core, &v("bingx")).is_err());
    // Биржа без имени своей сети: в новой базе venue.bsc_network не обязательна, но хоть одна сеть нужна.
    let s = &core.inner.deps.settings;
    s.set(
        "venue.base_network",
        Scope::Venue("mexc".into()),
        None,
        "тест",
    )
    .await
    .unwrap();
    let at = At {
        venue: Some("mexc"),
        coin: None,
    };
    let e = own_nets::read(s, at).unwrap_err();
    assert!(e.message.contains("ни одного имени сети"), "{}", e.message);
}
