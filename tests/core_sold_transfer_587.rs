//! Файл: tests/core_sold_transfer_587.rs
//! Что делает: решение 587 — перевод с вводом человека насквозь: «Продано вручную» → закрытие → бот везёт на площадку
//! покупки свою выручку минус комиссия и ввод одной суммой → «вернулись». Данные — запись: сеть USDT BEP20 BingX
//! (комиссия вывода 0.15, tests/usdt277_common) и настоящий перевод 58.69 USDT блока 129702236
//! (tests/data/receipts_2026-10-25/responses.json, 0x3263…0835): ушло 58.84 — пришло 58.69. Как 58.84 делится на выручку
//! бота и ввод — параметр теста. Денег на счёте меньше — вывода нет, часть ждёт кнопки.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/{sold_587_common, usdt277_common, receipts_common, replay_587_common}.

mod receipts_common;
mod replay_587_common;
mod sold_587_common;
mod usdt277_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::gateway::contract::VenueKind;
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::{d, deal, jct, sold, sold_manually, wait_deal};
use usdt277_common::{USDT, apply, set, start, usdt_check, v};

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";

/// Записанный перевод USDT: хеш и сумма прихода.
fn moved() -> Moved {
    let all = receipts_common::result(&receipts_common::load("responses.json"), "receipts 129702236");
    let r = all.as_array().unwrap().iter().find(|r| r["transactionHash"] == HASH).unwrap().clone();
    let log = &r["logs"][0];
    let token: alloy_primitives::Address = log["address"].as_str().unwrap().parse().unwrap();
    assert_eq!((token, r["status"].as_str()), (USDT, Some("0x1")));
    let units = i128::from_str_radix(log["data"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
    Moved { hash: HASH.into(), credited: Decimal::from_i128_with_scale(units, 18) }
}

/// Куплено на DEX, бот продал на BingX на 40 USDT (комиссия 0.04), остаток там же продал человек.
fn bought_on_dex(id: &str) -> Deal {
    let mut x = jct(id);
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bsc_dex"), v("bingx"), v("bingx"));
    x.sells[0].request.venue = v("bingx");
    (x.sells[0].filled_qty, x.sells[0].avg_price) = (d("4000"), d("0.01"));
    x.sells[0].fees[0].amount = d("0.04");
    (x.proceeds, x.invested, x.qty) = (sold(&x), d("60"), d("1888"));
    x
}

/// Ядро с двумя площадками записи; cash — свободно USDT на BingX.
async fn stand(name: &str, cash: &str) -> (Core, Replay) {
    let core = start(name).await;
    apply(&core, usdt_check());
    set(&core, None, "usdt_return.mode", json!("per_trade")).await;
    for id in ["bingx", "bsc_dex"] {
        set(&core, Some(id), "venue.quote_asset", json!("USDT")).await;
        set(&core, Some(id), "venue.status_poll_ms", json!(20)).await;
        set(&core, Some(id), "venue.bsc_network", json!("BEP20")).await;
    }
    set(&core, Some("bsc_dex"), "dex.net_currency", json!("USDT")).await;
    let tape = || Tape { coin: Some(Decimal::ZERO).into(), moved: Some(moved()), cash: d(cash).into(), ..Default::default() };
    let cex = Replay::new("bingx", VenueKind::Cex, tape());
    core.inner.deps.gw.register(Arc::new(cex.clone())).await;
    core.inner.deps.gw.register(Arc::new(Replay::new("bsc_dex", VenueKind::Dex, tape()))).await;
    (core, cex)
}

/// Возврат закончился (так или иначе).
fn ended(x: &Deal) -> bool {
    matches!(x.usdt_return, Some(UsdtReturn::Done { .. } | UsdtReturn::NotReturned { .. }))
}

#[tokio::test]
async fn bot_money_and_input_go_together() {
    let (core, cex) = stand("x587go", "58.84").await;
    save(&core, &bought_on_dex("x1JCT")).await;
    // 40 − 0.04 + 18.88 = 58.84.
    sold_manually(&core, "x1JCT", "18.88").await.unwrap();
    let x = wait_deal(&core, "x1JCT", ended).await;
    assert_eq!(x.step, Step::Closed);
    let Some(UsdtReturn::Done { credited, .. }) = &x.usdt_return else {
        panic!("ждали «вернулись»: {:?}", x.usdt_return)
    };
    assert_eq!(*credited, moved().credited);
    let out = cex.tape.withdrawn.lock().unwrap().clone();
    assert_eq!(out.iter().map(|w| w.amount).collect::<Vec<_>>(), vec![d("58.84")]);
    assert_eq!(x.return_cost_usd, Some(d("0.15")));
    let h = &x.human_sales[0];
    assert_eq!((h.amount, h.hold, h.seen), (d("18.88"), true, true));
}

#[tokio::test]
async fn unseen_input_is_not_sent() {
    // Человек ввёл 18.88, а на счёте только выручка бота: чужих денег бот не берёт и сам не повторяет.
    let (core, cex) = stand("x587no", "39.96").await;
    save(&core, &bought_on_dex("x2JCT")).await;
    sold_manually(&core, "x2JCT", "18.88").await.unwrap();
    let x = wait_deal(&core, "x2JCT", ended).await;
    let Some(UsdtReturn::NotReturned { amount, .. }) = &x.usdt_return else {
        panic!("ждали «не вернулись»: {:?}", x.usdt_return)
    };
    assert_eq!(*amount, d("58.84"));
    assert!(cex.tape.withdrawn.lock().unwrap().is_empty());
    assert!(!x.human_sales[0].hold && !x.human_sales[0].seen);
}
