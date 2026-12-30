//! Файл: tests/core_net_cash_530.rs
//! Что делает: решение 530 (шаг 5 плана сетей) — валюта своя у каждой сети, без зашитого USDT:
//! (1) сеть без валюты (dex.net_currency не задана) не торгует — ворота направления отказывают с причиной, уведомление
//! net.currency_unset ставится один раз на сеть; другая сеть при этом торгует;
//! (2) две сети с разными валютами (USDT у bsc_dex, USDC у arb_dex) — валюта и адрес денег у каждой своей сети, по
//! записанному справочнику сетей BingX 2026-11-21 (USDT BEP20, USDC ARBITRUM); суммы не смешиваются;
//! (3) валюта площадок направления ≠ валюте сети — отказ (конвертаций нет);
//! (4) перенос валюты живой базы (net_cash_migrate.rs): без сделок — не пишет ничего.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{net_cash, net_cash_migrate, registry_build}, arb::settings::net_currency, t489_common.
//! Моков нет: справочник сетей — записанный ответ BingX.

mod t489_common;

use serde_json::json;

use arb::core::types::{Asset, Direction};
use arb::core::{net_cash, net_cash_migrate, registry_build};
use arb::settings::net_currency;
use arb::settings::scope::Scope;
use t489_common::{NEW, arb_chain, feed, raw, set, start, v};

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

/// Монета сети `chain` (None — сеть по умолчанию, BSC) без адреса: ворота смотрят только на сеть. Ошибок нет.
fn coin(chain: Option<arb::core::types::ChainId>) -> Asset {
    Asset {
        chain,
        ticker: "CAKE".into(),
        contract: None,
    }
}

#[tokio::test]
async fn network_without_currency_does_not_trade_and_warns_once() {
    let core = start("net-cash-530-unset", true, true).await;
    let s = &core.inner.deps.settings;
    s.set(
        net_currency::KEY,
        Scope::Venue("arb_dex".into()),
        None,
        "тест",
    )
    .await
    .unwrap();
    let arb = dir(&coin(Some(arb_chain())), "bingx", "arb_dex");
    let e = net_cash::gate(&core, &arb, arb.asset.chain.as_ref(), "USDT").unwrap_err();
    assert!(e.contains("не задана валюта сети"), "{e}");
    assert!(e.contains("arb_dex"), "{e}");
    assert!(
        core.inner
            .net_cash_warned
            .lock()
            .unwrap()
            .contains(&v("arb_dex"))
    );
    // Второй отказ — без второго уведомления.
    net_cash::gate(&core, &arb, arb.asset.chain.as_ref(), "USDT").unwrap_err();
    assert_eq!(core.inner.net_cash_warned.lock().unwrap().len(), 1);
    // Цикл DEX ↔ DEX этой сети — тоже отказ.
    assert!(net_cash::of_cycle(&core, &v("arb_dex")).is_err());
    // Другая сеть (BSC) торгует как раньше.
    let bsc = dir(&coin(None), "bingx", "bsc_dex");
    assert_eq!(net_cash::gate(&core, &bsc, bsc.asset.chain.as_ref(), "USDT").unwrap(), "USDT");
    assert!(
        !core
            .inner
            .net_cash_warned
            .lock()
            .unwrap()
            .contains(&v("bsc_dex"))
    );
}

#[tokio::test]
async fn two_networks_keep_their_own_currency() {
    let core = start("net-cash-530-two", true, true).await;
    set(
        &core,
        net_currency::KEY,
        Scope::Venue("arb_dex".into()),
        json!("USDC"),
    )
    .await;
    assert_eq!(net_cash::of_tag(&core, None).unwrap(), "USDT");
    assert_eq!(net_cash::of_tag(&core, Some(&arb_chain())).unwrap(), "USDC");
    assert_eq!(net_cash::of_venue(&core, &v("arb_dex")).unwrap(), "USDC");
    // Биржа — валюта сети перевода биржи (сеть по умолчанию).
    assert_eq!(net_cash::of_venue(&core, &v("bingx")).unwrap(), "USDT");
    let bsc = dir(&coin(None), "bingx", "bsc_dex");
    let arb = dir(&coin(Some(arb_chain())), "bingx", "arb_dex");
    assert_eq!(net_cash::gate(&core, &bsc, bsc.asset.chain.as_ref(), "USDT").unwrap(), "USDT");
    assert_eq!(net_cash::gate(&core, &arb, arb.asset.chain.as_ref(), "USDC").unwrap(), "USDC");
    // Адрес денег сети — монеты валюты своей сети из записанного справочника BingX: USDT в BEP20, USDC в ARBITRUM.
    let list = feed(&core, NEW, raw(&core, NEW));
    let nets = core.inner.networks.read().unwrap().clone();
    let of = |ticker: &str, net: &str| {
        list.iter()
            .find(|i| i.network == net && i.asset.ticker == ticker)
            .and_then(|i| i.asset.contract)
            .unwrap()
    };
    let usdt = [(v("bingx"), "USDT".to_string().into())].into_iter().collect();
    let usdc = [(v("bingx"), "USDC".to_string().into())].into_iter().collect();
    assert_eq!(
        registry_build::usdt_address(&nets, &usdt, "USDT").unwrap(),
        of("USDT", "BEP20")
    );
    assert_eq!(
        registry_build::usdt_address_in(&nets, &usdc, Some(&arb_chain()), "USDC").unwrap(),
        of("USDC", "ARBITRUM")
    );
    // Биржа в USDT не даёт денег сети с валютой USDC (раздельный учёт, конвертаций нет).
    let e = registry_build::usdt_address_in(&nets, &usdt, Some(&arb_chain()), "USDC").unwrap_err();
    assert!(e.contains("USDC"), "{e}");
}

#[tokio::test]
async fn venue_currency_must_match_network_currency() {
    let core = start("net-cash-530-mismatch", true, true).await;
    set(
        &core,
        net_currency::KEY,
        Scope::Venue("arb_dex".into()),
        json!("USDC"),
    )
    .await;
    let arb = dir(&coin(Some(arb_chain())), "bingx", "arb_dex");
    let e = net_cash::gate(&core, &arb, arb.asset.chain.as_ref(), "USDT").unwrap_err();
    assert!(
        e.contains("USDT") && e.contains("USDC") && e.contains("конвертаций нет"),
        "{e}"
    );
    // Несовпадение — не «не задана»: уведомления о незаданной валюте нет.
    assert!(core.inner.net_cash_warned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn migration_without_deals_writes_nothing() {
    let core = start("net-cash-530-migrate", false, false).await;
    let s = &core.inner.deps.settings;
    s.set(
        net_currency::KEY,
        Scope::Venue("bsc_dex".into()),
        None,
        "тест",
    )
    .await
    .unwrap();
    assert!(core.inner.deals.lock().unwrap().is_empty());
    net_cash_migrate::run(&core).await;
    assert!(
        net_currency::of(s, "bsc_dex").is_err(),
        "новая база — валюту задаёт человек"
    );
}

#[tokio::test]
async fn migration_of_traded_base_writes_venue_currency() {
    let core = start("net-cash-530-migrate-live", false, false).await;
    let s = &core.inner.deps.settings;
    s.set(
        net_currency::KEY,
        Scope::Venue("bsc_dex".into()),
        None,
        "тест",
    )
    .await
    .unwrap();
    set(
        &core,
        "venue.quote_asset",
        Scope::Venue("bsc_dex".into()),
        json!("USDT"),
    )
    .await;
    // Бот уже торговал: в учёте есть сделка (сумм нет — только факт записи).
    let d = arb::core::deal::Deal::new(
        "m1".into(),
        dir(&coin(None), "bingx", "bsc_dex"),
        json!({}),
        rust_decimal::Decimal::ZERO,
    );
    core.inner.deals.lock().unwrap().insert("m1".into(), d);
    net_cash_migrate::run(&core).await;
    assert_eq!(net_currency::of(s, "bsc_dex").unwrap(), "USDT");
}
