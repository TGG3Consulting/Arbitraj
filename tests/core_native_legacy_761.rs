//! Файл: tests/core_native_legacy_761.rs
//! Что делает: решение 761 — в старой базе нативная монета есть и у сети не по умолчанию. Живой случай 28.12.2026: бот
//! Base, пары ETH к USDC у BingX, KuCoin и MEXC торгуются, а котировок нет — у записи «ETH, сеть Base» не было адреса
//! обёртки. Запись KuCoin 2026-11-04 (kucoin_currencies_v3.json): у ETH сеть base с пустым адресом, сеть bsc — токен.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (net_chain, reconcile_key), arb::venues::kucoin::networks_parse, t489_common. Моков нет:
//! адреса обёрток — ввод человека в dex.native_wrapped.

mod t489_common;

use alloy_primitives::{Address, address};
use serde_json::{Value, json};

use arb::core::Core;
use arb::core::reconcile_key::is_native_key_at;
use arb::core::types::{ChainId, CoinNetworkInfo};
use arb::gateway::contract::VenueKind;
use arb::gateway::own_nets;
use arb::settings::read::At;
use arb::settings::scope::Scope;
use arb::venues::kucoin::networks_parse;
use t489_common::{set, start, v};

const WETH_BASE: Address = address!("4200000000000000000000000000000000000006");
const WBNB: Address = address!("bb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c");
/// Токен ETH в сети BSC — из записи KuCoin.
const ETH_BSC: Address = address!("2170ed0880ac9a755fd29b2688956bd959f933f8");

/// Старая база: kucoin, bsc_dex (сеть по умолчанию), base_dex; нативные монеты обеих сетей заданы. Ошибок нет.
async fn core(name: &str, base_on: bool) -> Core {
    let core = start(name, true, false).await;
    *core.inner.kinds.write().unwrap() = vec![
        (v("kucoin"), VenueKind::Cex),
        (v("bsc_dex"), VenueKind::Dex),
        (v("base_dex"), VenueKind::Dex),
    ];
    for (venue, name, val) in [
        ("kucoin", "venue.enabled", json!(true)),
        ("kucoin", "venue.bsc_network", json!("bsc")),
        ("kucoin", "venue.base_network", json!("base")),
        ("bsc_dex", "dex.native_ticker", json!("BNB")),
        ("bsc_dex", "dex.native_wrapped", json!(format!("{WBNB:#x}"))),
        ("base_dex", "dex.chain", json!("base")),
        ("base_dex", "dex.native_ticker", json!("ETH")),
        (
            "base_dex",
            "dex.native_wrapped",
            json!(format!("{WETH_BASE:#x}")),
        ),
        ("base_dex", "venue.enabled", json!(base_on)),
    ] {
        set(&core, name, Scope::Venue(venue.into()), val).await;
    }
    core
}

/// Записи ETH из справочника KuCoin через ядро (net_chain::prepare, как registry_sync.rs): (сеть биржи → запись).
fn eth(core: &Core, net: &str) -> CoinNetworkInfo {
    let raw =
        std::fs::read_to_string("tests/data/cex_samples_2026_11_04/kucoin_currencies_v3.json");
    let mut data: Value = serde_json::from_str(&raw.unwrap()).unwrap();
    if let Some(d) = data.get_mut("data") {
        data = d.take();
    }
    let at = At {
        venue: Some("kucoin"),
        coin: None,
    };
    let own = own_nets::read(&core.inner.deps.settings, at).unwrap();
    let list = networks_parse::parse(&data, own, &v("kucoin"), false)
        .unwrap()
        .list;
    arb::core::net_chain::prepare(core, &v("kucoin"), list)
        .into_iter()
        .find(|i| i.asset.ticker == "ETH" && i.network == net)
        .unwrap_or_else(|| panic!("нет записи ETH {net}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_coin_of_another_network_gets_its_wrapper() {
    let core = core("native-legacy-761", true).await;
    let base = eth(&core, "base");
    assert_eq!(base.asset.chain, Some(ChainId("base".into())));
    assert_eq!(base.asset.contract, Some(WETH_BASE), "ETH Base торгуется");
    let bsc = eth(&core, "bsc");
    assert_eq!((bsc.asset.chain, bsc.asset.contract), (None, Some(ETH_BSC)));
    assert!(is_native_key_at(&core, &v("base_dex"), "ETH"));
    assert!(!is_native_key_at(&core, &v("base_dex"), "BNB"));
    assert!(is_native_key_at(&core, &v("bsc_dex"), "BNB"));
    assert!(!is_native_key_at(&core, &v("bsc_dex"), "ETH"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_with_disabled_dex_stays_without_wrapper() {
    let core = core("native-legacy-761-off", false).await;
    let base = eth(&core, "base");
    assert_eq!((base.asset.chain, base.asset.contract), (None, None));
}
