//! Файл: tests/cex_account_534.rs
//! Что делает: решение 534 (517 п. 7, вариант «В» вопроса шага 8) — аккаунт биржи сети (venue.account_chain): перевод
//! без сделки между биржами с аккаунтом одной сети идёт по ней, даже если валюта (USDC) у двух сетей процесса (Base и
//! Ethereum); аккаунт общий у одной из бирж — отказ с причиной; биржа берёт записи справочника только своей сети;
//! без настройки и в старой базе — как раньше (шаг 8: две сети одной валюты — отказ). Записанные справочники BingX и
//! MEXC 2026-11-21 (помощники — t533_common).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (cex_account, cex_net, usdt_return), t533_common. Моков нет.

mod t533_common;

use serde_json::json;

use arb::core::cex_account;
use arb::core::cex_net::Own;
use arb::core::types::ChainId;
use arb::core::usdt_return;
use arb::settings::scope::Scope;
use t533_common::{base, core, feed, set, v};

const TWO_USDC: [(&str, &str, &str); 2] = [
    ("base_dex", "base", "USDC"),
    ("eth_dex", "ethereum", "USDC"),
];

#[tokio::test]
async fn account_of_one_network_picks_transfer_network() {
    let nets = [("venue.base_network", ["BASE", "BASE"])];
    let core = core("acc-534", true, "USDC", &nets, &TWO_USDC).await;
    feed(&core, "USDC", Some(&base()));
    // Без привязки — как в шаге 8: USDC у двух сетей, сеть не выбрать.
    let e = usdt_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap_err();
    assert!(e.contains("у нескольких сетей"), "{e}");
    // Аккаунт bingx — сети base, mexc — общий: деньги между ботами сетей не переходят.
    let sc = |id: &str| Scope::Venue(id.into());
    set(&core, cex_account::KEY, sc("bingx"), json!("base")).await;
    let e = usdt_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap_err();
    assert!(e.contains("общий"), "{e}");
    // Оба аккаунта — сети base: перевод по base.
    set(&core, cex_account::KEY, sc("mexc"), json!("base")).await;
    let ok = usdt_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap();
    assert_eq!(ok.chain, Some(base()));
    // Биржа сети base не берёт записи сети ethereum.
    let s = &core.inner.deps.settings;
    assert!(cex_account::keeps(s, &v("bingx"), &base()));
    assert!(!cex_account::keeps(
        s,
        &v("bingx"),
        &ChainId("ethereum".into())
    ));
    // Аккаунты разных сетей — отказ.
    set(&core, cex_account::KEY, sc("mexc"), json!("ethereum")).await;
    let e = usdt_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap_err();
    assert!(e.contains("сети ethereum"), "{e}");
}

#[tokio::test]
async fn legacy_base_ignores_account_network() {
    let core = core("acc-534-old", false, "USDT", &[], &TWO_USDC).await;
    set(
        &core,
        cex_account::KEY,
        Scope::Venue("bingx".into()),
        json!("base"),
    )
    .await;
    let s = &core.inner.deps.settings;
    assert_eq!(cex_account::of(s, &v("bingx")), None);
    assert!(cex_account::keeps(
        s,
        &v("bingx"),
        &ChainId("ethereum".into())
    ));
}
