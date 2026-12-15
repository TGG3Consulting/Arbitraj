//! Файл: tests/net_record_532_core.rs
//! Что делает: решение 532 (шаг 7 плана сетей) на работающем ядре и записанном справочнике сетей BingX 2026-10-24
//! (tests/data/bingx_2026-10-24, config_getall.json; разбор адаптера по своим сетям — t489_common::raw), процесс BSC +
//! Arbitrum (t489_common::start: bsc_dex и arb_dex включены, dex.chain у обеих):
//! (1) старая база (живая база BSC) — записи сети BEP20 без сети (None), USDT BEP20 с адресом, BNB BEP20 получает адрес
//!     обёртки (решение 62), сеть bsc_dex — None, валюта записи без сети — USDT; всё как раньше;
//! (2) новая база (метка storage/base_mark.rs) — те же записи с явной сетью Some(bsc), BNB BEP20 — адрес обёртки в своей
//!     сети (core/native_nets.rs), ARBITRUM — Some(arbitrum), сеть bsc_dex — Some(bsc), запись без сети — отказ с
//!     причиной (net_cash::of_tag), dex.default_chain не читается.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (chain, net_cash, net_chain), t489_common. Моков нет: адрес обёртки — ввод человека в
//! настройке dex.native_wrapped (как tests/core_coin_by_address_review.rs).

mod t489_common;

use alloy_primitives::{Address, address};
use serde_json::json;

use arb::core::Core;
use arb::core::types::{ChainId, CoinNetworkInfo};
use arb::settings::scope::Scope;
use t489_common::{OLD, raw, set, start, v};

/// Адрес USDT BEP20 из записанного ответа BingX (config_getall.json).
const USDT_BSC: Address = address!("0x55d398326f99059ff775485246999027b3197955");
/// Обёртка нативной монеты BSC (WBNB) — ввод человека в dex.native_wrapped.
const WBNB: Address = address!("0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c");

/// Ядро BSC + Arbitrum на старой или новой базе, с нативной монетой BSC в настройках bsc_dex.
async fn core(name: &str, new_base: bool) -> Core {
    let core = start(name, true, true).await;
    if new_base {
        core.inner.deps.db.mark_new_base().unwrap();
    }
    let bsc = Scope::Venue("bsc_dex".into());
    set(&core, "dex.native_ticker", bsc.clone(), json!("BNB")).await;
    set(
        &core,
        "dex.native_wrapped",
        bsc,
        json!(format!("{WBNB:#x}")),
    )
    .await;
    core
}

/// Запись справочника по тикеру и имени сети биржи. Паника — записи нет.
fn rec<'a>(list: &'a [CoinNetworkInfo], ticker: &str, net: &str) -> &'a CoinNetworkInfo {
    list.iter()
        .find(|i| i.asset.ticker == ticker && i.network == net)
        .unwrap_or_else(|| panic!("нет записи {ticker} {net}"))
}

/// Справочник BingX через ядро (net_chain::prepare, как registry_sync.rs). Ошибок нет.
fn prepared(core: &Core) -> Vec<CoinNetworkInfo> {
    arb::core::net_chain::prepare(core, &v("bingx"), raw(core, OLD))
}

/// Старая база: записи BSC без сети, BNB — адрес обёртки, как раньше.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_base_bsc_records_stay_without_net() {
    let core = core("rec-532-old", false).await;
    let list = prepared(&core);
    let usdt = rec(&list, "USDT", "BEP20");
    assert_eq!(
        (usdt.asset.chain.clone(), usdt.asset.contract),
        (None, Some(USDT_BSC))
    );
    let bnb = rec(&list, "BNB", "BEP20");
    assert_eq!(
        (bnb.asset.chain.clone(), bnb.asset.contract),
        (None, Some(WBNB))
    );
    let arb = rec(&list, "USDT", "ARBITRUM");
    assert_eq!(arb.asset.chain, Some(ChainId("arbitrum".into())));
    assert_eq!(
        arb::core::chain::tag_of_dex(&core, &v("bsc_dex")).unwrap(),
        None
    );
    assert_eq!(arb::core::net_cash::of_tag(&core, None).unwrap(), "USDT");
}

/// Новая база: те же записи — с явной сетью; запись без сети — отказ с причиной.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_base_bsc_records_carry_their_net() {
    let core = core("rec-532-new", true).await;
    let bsc = Some(ChainId("bsc".into()));
    let list = prepared(&core);
    let usdt = rec(&list, "USDT", "BEP20");
    assert_eq!(
        (usdt.asset.chain.clone(), usdt.asset.contract),
        (bsc.clone(), Some(USDT_BSC))
    );
    let bnb = rec(&list, "BNB", "BEP20");
    assert_eq!(
        (bnb.asset.chain.clone(), bnb.asset.contract),
        (bsc.clone(), Some(WBNB))
    );
    let arb = rec(&list, "USDT", "ARBITRUM");
    assert_eq!(arb.asset.chain, Some(ChainId("arbitrum".into())));
    assert!(
        list.iter()
            .all(|i| i.asset.contract.is_none() || i.asset.chain.is_some()),
        "в новой базе адрес — только у записи с сетью"
    );
    assert_eq!(
        arb::core::chain::tag_of_dex(&core, &v("bsc_dex")).unwrap(),
        bsc
    );
    let e = arb::core::net_cash::of_tag(&core, None).unwrap_err();
    assert!(e.contains("новая база: у записи нет сети"), "{e}");
    assert_eq!(
        arb::core::net_cash::of_tag(&core, bsc.as_ref()).unwrap(),
        "USDT"
    );
}
