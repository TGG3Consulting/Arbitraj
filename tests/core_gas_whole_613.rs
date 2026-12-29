//! Файл: tests/core_gas_whole_613.rs
//! Что проверяет: решение 613 (п. 2, 7) — «Купить газ» и ручной перевод USDT целиком: команда человека → площадка → зачисление на
//! кошелёк DEX. Площадки — tests/replay_587_common; данные BingX записанные: стакан BNB-USDT (tests/data/buy_bound_591/
//! bnb.json), сети BNB и USDT (config_getall.json), перевод 58.69 USDT (0x3263…0835). Сумма 20 USDT, ставка комиссии 0.1 %,
//! пара и сколько BNB пришло — параметр теста.
//! - куплено, выведено, зачислено — один ордер и один вывод на адрес кошелька;
//! - на ордер ответа нет (Timeout) — «исход покупки неизвестен»: вывода нет, второй раз не покупает;
//! - ордер отклонён — USDT на месте, купить можно снова;
//! - на вывод ответ не разобран — ни новой покупки, ни «Повторить вывод»;
//! - ручной перевод: зачислено — записи нет; ответа нет — та же пара ждёт человека.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{usdt_return_common, usdt277_common, replay_587_common}.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;
mod usdt_return_common;

use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use alloy_primitives::{Address, address};
use arb::core::Core;
use arb::core::gas_buy::{Stage, current};
use arb::core::native;
use arb::core::types::*;
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::gateway::frozen::{BookFee, FrozenBook};
use replay_587_common::shop::Shop;
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use usdt_return_common::{dir, start_with};
use usdt277_common::{bingx_usdt, v};

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
const WBNB: Address = address!("0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c");

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn bnb() -> Asset {
    Asset { chain: None, ticker: "BNB".into(), contract: Some(WBNB) }
}

/// Записанный стакан BNB-USDT (у BingX продавцы — от худшей цены к лучшей).
fn book() -> FrozenBook {
    let text = std::fs::read_to_string("tests/data/buy_bound_591/bnb.json").unwrap();
    let rec: serde_json::Value = serde_json::from_str(&text).unwrap();
    let side = |k: &str| -> Vec<PriceLevel> {
        let rows = rec["book"]["data"][k].as_array().unwrap();
        rows.iter().map(|r| PriceLevel { price: d(r[0].as_str().unwrap()), qty: d(r[1].as_str().unwrap()) }).collect()
    };
    let mut asks = side("asks");
    asks.sort_by_key(|l| l.price);
    let now = chrono::Utc::now();
    let book = OrderBook { venue: v("bingx"), asset: bnb(), bids: side("bids"), asks, exchange_time: None, received_at: now, cash: arb::core::types::Cash::Base };
    let fee = BookFee::in_received(d("0.001"), Side::Buy, "BNB", "USDT");
    FrozenBook { venue: v("bingx"), asset: bnb(), side: Side::Buy, book, fee, taken_at: now }
}

/// Ядро с кошельком DEX `w`. fails — чем отвечает биржа на ордер; came — сколько зачислено на DEX (None — на вывод ответа нет).
async fn stand(w: &str, fails: Option<ErrorCode>, came: Option<&str>) -> (Core, Replay) {
    let moved = || came.map(|c| Moved { hash: HASH.into(), credited: d(c) });
    let tape = |shop| Tape { coin: Some(d("1")).into(), cash: d("100").into(), moved: moved(), shop, ..Default::default() };
    let shop = Shop { book: book(), nets: bingx_usdt().0, fails };
    let extra = vec![
        (Some("bsc_dex"), "dex.gas_ticker", json!("BNB")),
        (Some("bsc_dex"), "dex.native_ticker", json!("BNB")),
        (Some("bsc_dex"), "dex.native_wrapped", json!(WBNB.to_string())),
        (Some("bingx"), "venue.book_stale_ms", json!(60_000)),
    ];
    let path = dir(&format!("613{w}"));
    let start = async |set| {
        let core = start_with(&path, None, set).await.0;
        let wallets = core.inner.deps.settings.accounts();
        wallets.add(w, w, &format!("wallet.{w}.key"), w, "тест").await.unwrap();
        core
    };
    let (core, cex, _) = stand::stand(start, extra, (tape(Some(shop)), tape(None))).await;
    let nets = native::map(&core, &v("bingx"), bingx_usdt().0);
    core.inner.networks.write().unwrap().insert(v("bingx"), Arc::new(nets));
    let pair = SpotPairState {
        ticker: "BNB".into(),
        status: 1,
        online: true,
        api_buy: true,
        api_sell: true,
        step_size: d("0.001"),
        min_notional: Some(d("1")),
        max_notional: None,
        min_qty: None,
        max_qty: None,
        order_block: None,
        price_band: None,
        cash: arb::core::types::Cash::Base,
    };
    let (tickers, loaded_at) = (vec!["BNB".to_string()], chrono::Utc::now());
    let event = MarketEvent::SpotPairs { venue: v("bingx"), tickers, pairs: vec![pair], loaded_at, cut: vec![] };
    core.inner.market.write().unwrap().apply(event);
    (core, cex)
}

async fn press(core: &Core, action: ManualAction) -> Result<String, String> {
    let (source, by) = (CommandSource::Ui, Some("тест".into()));
    core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
}

async fn buy(core: &Core, w: &str) -> Result<String, String> {
    press(core, ManualAction::BuyGas { dex: "bsc_dex".into(), wallet: w.into(), cex: "bingx".into(), usdt: "20".into() }).await
}

/// (ордеров, выводов).
fn asked(cex: &Replay) -> (usize, usize) {
    (cex.asked(), cex.tape.tried.load(Ordering::SeqCst))
}

#[tokio::test]
async fn gas_is_bought_withdrawn_and_credited() {
    let (core, cex) = stand("w613ok", None, Some("0.043456")).await;
    let text = buy(&core, "w613ok").await.unwrap();
    assert!(text.contains("зачислено 0.043456 BNB"), "{text}");
    assert_eq!(asked(&cex), (1, 1));
    let sent = cex.tape.withdrawn.lock().unwrap()[0].clone();
    // 20 USDT по 446.96 — 0.044 BNB, комиссия 0.1 % — монетой.
    assert_eq!((sent.asset.ticker.as_str(), sent.amount), ("BNB", d("0.043956")));
    assert_eq!(sent.address, "0x7f179f0808d7c43f750d154e026c07c069ae97ba", "адрес кошелька");
    assert_eq!(current("w613ok").unwrap().stage, Stage::Credited(HASH.into()));
}

#[tokio::test]
async fn order_without_answer_is_unknown_outcome() {
    let (core, cex) = stand("w613lost", Some(ErrorCode::Timeout), Some("0.043456")).await;
    let e = buy(&core, "w613lost").await.unwrap_err();
    assert!(e.contains("исход ордера на bingx неизвестен") && !e.contains("USDT на месте"), "{e}");
    assert_eq!(current("w613lost").unwrap().stage, Stage::BuyUnknown);
    let e = buy(&core, "w613lost").await.unwrap_err();
    assert!(e.contains("Проверено, снять"), "{e}");
    assert_eq!(asked(&cex), (1, 0), "второго ордера и вывода нет");
}

#[tokio::test]
async fn rejected_order_leaves_money_in_place() {
    let (core, cex) = stand("w613no", Some(ErrorCode::OrderRejected), Some("0.043456")).await;
    for n in 1..=2 {
        let e = buy(&core, "w613no").await.unwrap_err();
        assert!(e.contains("USDT на месте"), "{e}");
        assert_eq!(asked(&cex), (n, 0), "купить можно снова, вывода нет");
    }
}

#[tokio::test]
async fn withdrawal_without_answer_blocks_both_buttons() {
    let (core, cex) = stand("w613wd", None, None).await;
    let e = buy(&core, "w613wd").await.unwrap_err();
    assert!(e.contains("исход вывода неизвестен"), "{e}");
    let again = ManualAction::RetryGasWithdraw { dex: "bsc_dex".into(), wallet: "w613wd".into(), cex: "bingx".into() };
    for e in [buy(&core, "w613wd").await.unwrap_err(), press(&core, again).await.unwrap_err()] {
        assert!(e.contains("Проверено, снять"), "{e}");
    }
    assert_eq!(asked(&cex), (1, 1));
}

#[tokio::test]
async fn manual_transfer_goes_through_and_waits_when_unknown() {
    let go = |w: &str| ManualAction::TransferUsdt {
        from: "bingx".into(),
        from_wallet: None,
        to: "bsc_dex".into(),
        to_wallet: Some(w.into()),
        amount: "58.84".into(),
    };
    let rows = |core: &Core| core.manual_records().into_iter().filter(|r| r.kind == RecordKind::UsdtMove).count();
    let (core, cex) = stand("w613t1", None, Some("58.69")).await;
    let text = press(&core, go("w613t1")).await.unwrap();
    assert!(text.contains("зачислено 58.69"), "{text}");
    assert_eq!((asked(&cex), rows(&core)), ((0, 1), 0));
    let (core, cex) = stand("w613t2", None, None).await;
    let e = press(&core, go("w613t2")).await.unwrap_err();
    assert!(e.contains("мог уйти"), "{e}");
    let e = press(&core, go("w613t2")).await.unwrap_err();
    assert!(e.contains("Проверено, снять"), "{e}");
    assert_eq!((asked(&cex), rows(&core)), ((0, 1), 1), "второго вывода нет");
}
