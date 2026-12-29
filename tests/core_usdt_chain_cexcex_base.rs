//! Файл: tests/core_usdt_chain_cexcex_base.rs
//! Что делает: живой бот 29.11.2026 (сборка 087153750) — все направления биржа → биржа по USDC с переводом в сети Base
//! отказаны «ни одна биржа не сообщила адрес котируемой монеты (USDT) в сети base»: расчёт (dirctx.rs) брал USDT в
//! сети монеты, а возврат биржа → биржа (cash_return::route_asset) идёт в сети по умолчанию. Проверяется общее правило
//! core/cash_chain.rs на записанном справочнике сетей BingX 2026-11-21 (tests/data/bingx_2026-11-21/config_getall.json:
//! USDC есть в сети BASE, USDT в BASE нет — как в живом отказе):
//! (1) биржа ↔ биржа по монете Base — сеть USDT направления = сеть возврата route_asset (по умолчанию), адрес — USDT
//! BEP20, имя сети возврата у B — BEP20 (как берёт перегон, transfers::network), а не имя сети монеты;
//! (2) биржа ↔ биржа по монете BSC — как раньше (сеть по умолчанию, имя сети монеты у B);
//! (3) биржа ↔ DEX — сеть USDT = сеть монеты, как раньше; сеть перегона — сеть стороны DEX.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{cash_chain, cash_return, registry_chains, transfers}, t489_common. Моков нет.

mod t489_common;

use std::str::FromStr;

use alloy_primitives::Address;
use serde_json::{Value, json};

use arb::core::Core;
use arb::core::cex_net::Own;
use arb::core::types::{Asset, ChainId, Direction};
use arb::core::{cash_chain, cash_return, registry_chains, transfers};
use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use t489_common::{NEW, arb_chain, feed, raw, set, start, v};

/// Сеть Base ядра. Ошибок нет.
fn base() -> ChainId {
    ChainId("base".into())
}

/// Адрес монеты `coin` в сети `net` из записанного справочника BingX 2026-11-21. Паника — записи нет.
fn recorded(coin: &str, net: &str) -> Address {
    let path = format!("tests/data/{NEW}/config_getall.json");
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let c = data["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["coin"] == coin)
        .unwrap();
    let n = c["networkList"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["network"] == net)
        .unwrap();
    Address::from_str(n["contractAddress"].as_str().unwrap()).unwrap()
}

/// Ядро: bingx и mexc (биржи, USDT), bsc_dex и arb_dex; справочник сетей BingX записи; USDT ядра — как у rebuild.rs.
/// Паника — запись настроек не прошла.
async fn core(name: &str) -> (Core, Address) {
    let core = start(name, true, true).await;
    core.inner
        .kinds
        .write()
        .unwrap()
        .push((v("mexc"), VenueKind::Cex));
    let mx = Scope::Venue("mexc".into());
    set(&core, "venue.enabled", mx.clone(), json!(true)).await;
    set(&core, "venue.quote_asset", mx, json!("USDT")).await;
    let list = feed(&core, NEW, raw(&core, NEW));
    let bsc = list
        .iter()
        .find(|i| i.network == "BEP20" && i.asset.ticker == "USDT")
        .and_then(|i| i.asset.contract)
        .unwrap();
    assert_eq!(bsc, recorded("USDT", "BEP20"));
    *core.inner.usdt.write().unwrap() = Ok(bsc);
    // В записи BingX USDT в ARBITRUM есть, в BASE — нет (живой отказ).
    core.inner
        .usdt_other
        .write()
        .unwrap()
        .insert(arb_chain(), recorded("USDT", "ARBITRUM"));
    (core, bsc)
}

/// Направление монеты `asset` с покупкой на `a` и продажей на `b`. Ошибок нет.
fn dir(asset: &Asset, a: &str, b: &str) -> Direction {
    Direction {
        asset: asset.clone(),
        buy_on: v(a),
        sell_on: v(b),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}

#[tokio::test]
async fn cex_cex_base_coin_uses_return_network_usdt() {
    let (core, bsc) = core("usdt-chain-cexcex-base").await;
    let usdc = Asset {
        chain: Some(base()),
        ticker: "USDC".into(),
        contract: Some(recorded("USDC", "BASE")),
    };
    // Живой отказ: USDT в сети монеты (Base) не сообщила ни одна биржа.
    let e = registry_chains::usdt_of(&core, Some(&base())).unwrap_err();
    assert!(e.contains("в сети base"), "{e}");
    for (a, b) in [("mexc", "bingx"), ("bingx", "mexc")] {
        let d = dir(&usdc, a, b);
        let tag = cash_chain::of_dir(&core, &d).unwrap();
        assert_eq!(tag, None, "{a} → {b}: сеть возврата — по умолчанию");
        let addr = registry_chains::usdt_of(&core, tag.as_ref()).unwrap();
        assert_eq!(addr, bsc);
        // То же, что у самого перегона выручки B → A.
        // Решение 533: возврат сделки — с монетой направления (старая база — сеть по умолчанию, как раньше).
        let own = Own::Coin(d.asset.chain.as_ref());
        let route = cash_return::route_asset(&core, &d.sell_on, &d.buy_on, own).unwrap();
        assert_eq!((route.chain.clone(), route.contract), (tag, Some(addr)));
    }
    // Имя сети возврата у B (комиссия возврата, DirCtx.usdt_b): как у перегона, а не имя сети монеты.
    let d = dir(&usdc, "mexc", "bingx");
    let own = Own::Coin(d.asset.chain.as_ref());
    let cash = cash_return::route_asset(&core, &d.sell_on, &d.buy_on, own).unwrap();
    let net = cash_chain::return_net(&core, &d, &cash, "BASE").unwrap();
    assert_eq!(net, "BEP20");
    assert_eq!(net, transfers::network(&core, &cash, &d.sell_on).unwrap());
}

#[tokio::test]
async fn bsc_and_dex_directions_unchanged() {
    let (core, bsc) = core("usdt-chain-unchanged").await;
    // (2) биржа ↔ биржа по монете BSC: сеть по умолчанию, имя сети — монеты у B (как раньше).
    let usdc_bsc = Asset {
        chain: None,
        ticker: "USDC".into(),
        contract: Some(recorded("USDC", "BEP20")),
    };
    let d = dir(&usdc_bsc, "mexc", "bingx");
    assert_eq!(cash_chain::of_dir(&core, &d).unwrap(), None);
    let cash = Asset {
        chain: None,
        ticker: "USDT".into(),
        contract: Some(bsc),
    };
    let net = cash_chain::return_net(&core, &d, &cash, "ИМЯ_СЕТИ_МОНЕТЫ").unwrap();
    assert_eq!(
        net, "ИМЯ_СЕТИ_МОНЕТЫ",
        "BSC: имя сети монеты у B, как раньше"
    );
    // (3) биржа ↔ DEX: USDT — в сети монеты (токен пула DEX), как раньше.
    let usdc_base = Asset {
        chain: Some(base()),
        ticker: "USDC".into(),
        contract: Some(recorded("USDC", "BASE")),
    };
    for (a, b) in [("bingx", "arb_dex"), ("arb_dex", "bingx")] {
        let tag = cash_chain::of_dir(&core, &dir(&usdc_base, a, b)).unwrap();
        assert_eq!(tag, Some(base()), "{a} → {b}: сеть монеты");
    }
    assert_eq!(
        cash_chain::of_dir(&core, &dir(&usdc_bsc, "bingx", "bsc_dex")).unwrap(),
        None
    );
    // Сеть перегона биржа ↔ DEX — сеть стороны DEX (как route_asset до правки).
    let (at, tag) = cash_chain::route(&core, &v("bingx"), &v("arb_dex"), Own::Free).unwrap();
    assert_eq!((at, tag), (v("arb_dex"), Some(arb_chain())));
    let (at, tag) = cash_chain::route(&core, &v("arb_dex"), &v("bingx"), Own::Free).unwrap();
    assert_eq!((at, tag), (v("arb_dex"), Some(arb_chain())));
    let (at, tag) = cash_chain::route(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap();
    assert_eq!((at, tag), (v("bingx"), None));
    // Правило без ядра (пересчёт «без потолка») — то же: сторона DEX — сеть монеты, биржа ↔ биржа — по умолчанию
    // (старая база; новая — сеть монеты, решение 533: tests/cex_net_533.rs).
    assert_eq!(
        cash_chain::by_kinds(true, true, Some(&base())),
        Some(base())
    );
    assert_eq!(cash_chain::by_kinds(true, false, Some(&base())), None);
    assert_eq!(cash_chain::by_kinds(true, false, None), None);
}
