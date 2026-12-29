//! Файл: tests/core_coin_account_rest02.rs
//! Что делает: аудит rest_02 — монета биржи одна на все сети (решение 416, шапка core/coin_account.rs):
//! (0) карта «(биржа, сеть, адрес) → тикер биржи» заполняется по справочнику (core/coin_account_fill.rs): две сети
//!     одного тикера на одной бирже дают один ключ счёта; на DEX сеть разделяет; присутствие с конфликтом тикеров
//!     в карту не идёт;
//! (0б) встречная сделка той же монеты биржи из другой сети (core/coin_counter_net.rs): BSC BingX → DEX идёт —
//!     Ethereum DEX → BingX по тому же тикеру не входит; то же направление — входит; встречная закрыта — входит;
//! (1) кнопка «Продать» на «Балансах» (core/balance_sell_check.rs): монеты тикера по всем сетям (assets_of — карта
//!     тикеров), «уже продаётся» и «в сделке» — по любой сети.
//! Данные: адреса USDT сетей BEP20 и ERC20 — из записанного справочника сетей BingX
//! (tests/data/bingx_2026-10-24/config_getall.json, coin USDT, networkList: BEP20 0x55d3…7955, ERC20 0xdac1…1ec7).
//! Ядро — t198_common (SQLite во временной папке; bingx, mexc — биржи, bsc_dex — DEX).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{coin_account, coin_account_fill, coin_ride, balance_sell_check, ticker_index, ledger}.

mod t198_common;

use std::collections::HashSet;

use alloy_primitives::{Address, address};
use arb::core::coin_account;
use arb::core::coin_account_fill::entries;
use arb::core::coin_key::CoinKey;
use arb::core::coin_ride;
use arb::core::deal::{Deal, Step};
use arb::core::engine::lk;
use arb::core::registry::{CoinEntry, Exclusion, Presence};
use arb::core::types::{Asset, ChainId, Direction, VenueId};
use serde_json::json;
use t198_common::{d, start};

/// USDT в сети BSC (BingX networkList, network BEP20).
const USDT_BSC: Address = address!("0x55d398326f99059ff775485246999027b3197955");
/// USDT в сети Ethereum (BingX networkList, network ERC20).
const USDT_ETH: Address = address!("0xdac17f958d2ee523a2206206994597c13d831ec7");

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn usdt(chain: Option<&str>, addr: Address) -> Asset {
    Asset {
        ticker: "USDT".into(),
        chain: chain.map(|c| ChainId(c.into())),
        contract: Some(addr),
    }
}

fn presence(venue: &str, excluded: Vec<Exclusion>) -> Presence {
    Presence {
        venue: v(venue),
        ticker: "USDT".into(),
        network: None,
        can_receive: true,
        can_send: true,
        can_buy: true,
        can_sell: true,
        excluded,
        info: None,
        via: None,
        more: vec![],
        base_off: vec![],
    }
}

fn coin(asset: Asset, presence: Vec<Presence>) -> CoinEntry {
    CoinEntry {
        asset,
        presence,
        block: None,
        problem: None,
        wait: None,
        cex_cex: None,
        cex_cex_off: vec![],
        cex_cex_deny: vec![],
    }
}

#[test]
fn two_chains_of_one_exchange_ticker_give_one_key() {
    // Своя биржа теста (карта — общая на процесс).
    let gate = v("gate");
    let bsc = ChainId("bsc".into());
    let (on_bsc, on_eth) = (usdt(None, USDT_BSC), usdt(Some("eth"), USDT_ETH));
    let coins = vec![
        coin(
            on_bsc.clone(),
            vec![
                presence("gate", vec![]),
                presence("bsc_dex", vec![]),
                presence(
                    "mexc",
                    vec![Exclusion::TickerConflict("USDT, USDT1".into())],
                ),
            ],
        ),
        coin(on_eth.clone(), vec![presence("gate", vec![])]),
    ];
    let cex: HashSet<VenueId> = [gate.clone(), v("mexc")].into();
    let list = entries(&coins, &cex, Some(&bsc));
    assert_eq!(
        list.len(),
        2,
        "только присутствия на бирже без конфликта тикеров: {list:?}"
    );
    assert!(list.iter().all(|e| e.venue == gate && e.ticker == "USDT"));
    assert_eq!(list[0].chain, bsc, "монета без сети — сеть по умолчанию");
    assert_eq!(list[1].chain, ChainId("eth".into()));

    assert_ne!(
        coin_account::key_with(&gate, &on_bsc, Some(&bsc)),
        coin_account::key_with(&gate, &on_eth, Some(&bsc)),
        "до заполнения карты — разные ключи (находка аудита)"
    );
    for e in &list {
        coin_account::remember(&e.venue, &e.chain, e.address, &e.ticker);
    }
    assert_eq!(
        coin_account::key_with(&gate, &on_bsc, Some(&bsc)),
        coin_account::key_with(&gate, &on_eth, Some(&bsc))
    );
    assert_eq!(
        coin_account::key_with(&gate, &on_eth, Some(&bsc)),
        CoinKey::Venue("USDT".into())
    );
    // DEX: сеть разделяет.
    assert_eq!(
        coin_account::key_with(&v("bsc_dex"), &on_bsc, Some(&bsc)),
        CoinKey::of(&on_bsc)
    );
    // Без сети по умолчанию монета без сети в карту не идёт.
    assert_eq!(entries(&coins, &cex, None).len(), 1);
}

/// BingX: USDT обеих сетей — тикер «USDT» (запись справочника сетей).
fn remember_bingx() {
    let bx = v("bingx");
    coin_account::remember(&bx, &ChainId("bsc".into()), USDT_BSC, "USDT");
    coin_account::remember(&bx, &ChainId("eth".into()), USDT_ETH, "USDT");
}

fn deal(id: &str, asset: Asset, buy: &str, sell: &str, step: Step, at: &str) -> Deal {
    let dir = Direction {
        asset,
        buy_on: v(buy),
        sell_on: v(sell),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let mut x = Deal::new(id.into(), dir, json!({}), d("1"));
    x.step = step;
    x.at = v(at);
    x.qty = d("100");
    x
}

#[tokio::test]
async fn counter_deal_from_other_chain_on_one_exchange_waits() {
    let core = start("rest02-counter").await;
    remember_bingx();
    let (bsc, eth) = (usdt(Some("bsc"), USDT_BSC), usdt(Some("eth"), USDT_ETH));
    let mut x = deal("X02", bsc, "bingx", "bsc_dex", Step::Transfer, "bingx");
    arb::core::ledger::save(&core, &x).await;

    let back = Direction {
        asset: eth.clone(),
        buy_on: v("eth_dex"),
        sell_on: v("bingx"),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let why = coin_ride::admit(&core, &back).unwrap_err();
    assert!(why.contains("встречная") && why.contains("X02"), "{why}");

    // То же направление другой сети — не встречная (решение 416: сети друг друга не ждут).
    let same = Direction {
        asset: eth.clone(),
        buy_on: v("bingx"),
        sell_on: v("eth_dex"),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    assert!(coin_ride::admit(&core, &same).is_ok());
    coin_ride::release(&core, &CoinKey::of(&eth), None);

    // Встречная закрыта — входит.
    x.step = Step::Closed;
    arb::core::ledger::save(&core, &x).await;
    assert!(coin_ride::admit(&core, &back).is_ok());
    coin_ride::release(&core, &CoinKey::of(&eth), None);
}

#[tokio::test]
async fn balance_sell_marks_every_chain_of_ticker() {
    let core = start("rest02-balance-sell").await;
    remember_bingx();
    let (bsc, eth) = (usdt(Some("bsc"), USDT_BSC), usdt(Some("eth"), USDT_ETH));
    let coins = vec![
        coin(bsc.clone(), vec![presence("bingx", vec![])]),
        coin(eth.clone(), vec![presence("bingx", vec![])]),
    ];
    *core.inner.tickers.write().unwrap() = arb::core::ticker_index::index_of(&coins);
    let bx = v("bingx");
    let all = arb::core::balance_sell_check::assets_of(&core, &bx, "USDT");
    assert_eq!(
        all,
        vec![bsc.clone(), eth.clone()],
        "монеты тикера во всех сетях"
    );
    assert_eq!(arb::core::balance_sell_check::busy(&core, &bx, &all), None);

    // Продажа кнопкой идёт по сети Ethereum — «уже продаётся» и для BSC.
    lk(&core.inner.balance_sells).insert(CoinKey::of(&eth));
    assert_eq!(
        arb::core::balance_sell_check::busy(&core, &bx, &all),
        Some(arb::core::balance_sell_check::SELLING)
    );
    lk(&core.inner.balance_sells).clear();

    // Незавершённая сделка сети Ethereum с монетами на BingX — «в сделке» для тикера целиком.
    let y = deal("Y02", eth, "eth_dex", "bingx", Step::Selling, "bingx");
    arb::core::ledger::save(&core, &y).await;
    assert_eq!(
        arb::core::balance_sell_check::busy(&core, &bx, &all),
        Some(arb::core::balance_sell_check::IN_DEAL)
    );
}
