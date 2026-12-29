//! Файл: tests/core_piece_drift_770.rs
//! Что проверяет: решение 770 (критик П2.2, М2) — общий возврат группы выше максимума вывода при расхождении основной валюты биржи с
//! отметкой: «ждёт повтора», вывода нет; настройку исправили — уходит сам теми же кусками, каждый один раз, и «вернулись» на всю сумму.
//! То же, если валюту сменили, пока шёл первый кусок: второй ждёт, первый не повторяется.
//! Площадки и суммы — как у tests/core_piece_refusal_613.rs (запись сети USDT BEP20 BingX, максимум вывода 30 — параметр теста).
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{sold_587_common, usdt277_common, replay_587_common}.

mod replay_587_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_group::{dropped, join};
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::ledger::{finish, save};
use arb::settings::scope::Scope;
use arb::settings::venue_quotes::{FIXED, KEY};
use replay_587_common::shop::Status;
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, start_with};
use sold_587_common::{d, jct, sold, wait_deal};
use usdt277_common::{bingx_usdt, usdt, v};

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
const LEAD: &str = "p1JCT";
const OTHER: &str = "p2JCT";

/// Куплено на DEX, бот продал всё на BingX на `usdt`.
fn selling(id: &str, usdt: &str) -> Deal {
    let mut x = jct(id);
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bsc_dex"), v("bingx"), v("bingx"));
    x.sells[0].request.venue = v("bingx");
    (x.sells[0].filled_qty, x.sells[0].avg_price) = (d(usdt) * d("100"), d("0.01"));
    x.sells[0].fees.clear();
    (x.proceeds, x.qty, x.step) = (sold(&x), Decimal::ZERO, Step::Selling);
    x
}

fn sent(cex: &Replay) -> Vec<Decimal> {
    cex.tape.withdrawn.lock().unwrap().iter().map(|w| w.amount).collect()
}

/// Основную валюту сменили мимо отметки — как на прежней сборке после отката.
fn quote_drift(core: &Core) {
    let bingx = Scope::Venue("bingx".into());
    core.inner.deps.settings.mark_now(KEY, bingx, |_| Some(json!("USDC")), "тест").unwrap();
}

async fn quote(core: &Core, ticker: &str) {
    core.inner.deps.settings.set(KEY, Scope::Venue("bingx".into()), Some(json!(ticker)), "тест").await.unwrap();
}

fn mark(core: &Core) {
    let bingx = Scope::Venue("bingx".into());
    core.inner.deps.settings.mark_now(FIXED, bingx, |_| Some(json!("USDT")), "тест").unwrap();
}

fn stands(x: &Deal) -> bool {
    matches!(&x.usdt_return, Some(UsdtReturn::Retrying { tries: 0, why, .. }) if why.contains("Верните USDT"))
}

/// Возврат закончен: два куска, каждый один раз, подпись на месте.
async fn finished(core: &Core, cex: &Replay) {
    let done = |x: &Deal| matches!(x.usdt_return, Some(UsdtReturn::Done { .. }));
    let x = wait_deal(core, LEAD, done).await;
    assert!(done(&x), "{:?} {:#?}", x.usdt_return, x.timeline);
    assert_eq!(sent(cex), vec![d("29.42"), d("29.42")], "два куска, каждый один раз");
    assert_eq!(x.usdt_return.as_ref().and_then(UsdtReturn::cur), Some("USDT"));
}

/// Группа из двух сделок закрыта, общий возврат ждёт: 58.84 при максимуме вывода 30.
async fn group(name: &str) -> (Core, Replay) {
    let path = dir(name);
    let tape = || Tape {
        coin: Some(Decimal::ZERO).into(),
        moved: Some(Moved { hash: HASH.into(), credited: d("28") }),
        cash: d("100").into(),
        ..Default::default()
    };
    let start = async |set| start_with(&path, Some((1, 3)), set).await.0;
    let (core, cex, _) = stand::stand(start, vec![], (tape(), tape())).await;
    let mut nets = bingx_usdt().0;
    nets.iter_mut().find(|n| n.asset == usdt()).unwrap().withdraw_max = Some(d("30"));
    core.inner.networks.write().unwrap().insert(v("bingx"), Arc::new(nets));
    join(&core, LEAD);
    for (id, usdt) in [(LEAD, "30"), (OTHER, "28.84")] {
        let mut x = selling(id, usdt);
        x.group = Some(Box::new(DealGroup::new(LEAD)));
        save(&core, &x).await;
        finish(&core, &mut x, Step::Closed, "продано").await;
    }
    (core, cex)
}

#[tokio::test]
async fn pieces_wait_for_currency_and_go_on() {
    let (core, cex) = group("t770piece").await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    quote(&core, "USDC").await;
    mark(&core);
    dropped(&core, &CoinKey::of(&jct(LEAD).direction.asset), LEAD);
    let x = wait_deal(&core, LEAD, stands).await;
    assert!(stands(&x), "{:?} {:#?}", x.usdt_return, x.timeline);
    assert!(sent(&cex).is_empty());
    quote(&core, "USDT").await;
    finished(&core, &cex).await;
}

/// Валюту сменили, пока первый кусок в пути: он доходит, второй ждёт; исправили — уходит только второй.
#[tokio::test]
async fn currency_changed_after_first_piece() {
    let (core, cex) = group("t770piece2").await;
    *cex.tape.status.lock().unwrap() = Status::Pending;
    mark(&core);
    dropped(&core, &CoinKey::of(&jct(LEAD).direction.asset), LEAD);
    for _ in 0..250 {
        if !sent(&cex).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    quote_drift(&core);
    *cex.tape.status.lock().unwrap() = Status::Sent;
    let x = wait_deal(&core, LEAD, stands).await;
    assert!(stands(&x), "{:?} {:#?}", x.usdt_return, x.timeline);
    let Some(UsdtReturn::Retrying { amount, .. }) = x.usdt_return else { unreachable!() };
    assert_eq!((sent(&cex), amount), (vec![d("29.42")], d("29.42")), "второй кусок не ушёл, ждёт ровно остаток");
    quote(&core, "USDT").await;
    finished(&core, &cex).await;
}
