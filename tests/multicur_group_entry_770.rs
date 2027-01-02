//! Файл: tests/multicur_group_entry_770.rs
//! Что проверяет: решение 770, П7.1, часть 2 — вход в группу докупки и глубина: другая пара тех же площадок начинает свою группу; на бирже впереди стоят только монеты своей пары,
//! и свежесть стакана, след продажи и ордер в полёте — тоже по паре; на DEX пулы общие — вся группа.
//! Проверка механизма, не запись: суммы составлены. Бот без списка валют — записи core_pool_own_t238, core_coin_reentry_t179.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_way,multicur_swap,multicur_ledger,multicur_money,multicur_net,t533}_common, arb::core.

#[path = "multicur_way_common/both.rs"]
mod both;
mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod multicur_way_common;
mod t533_common;

use std::sync::Arc;

use alloy_primitives::Address;
use arb::core::coin_key::CoinKey;
use arb::core::coin_ride::{Seat, admit, board, group_running, release};
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::op_error::OpError;
use arb::core::ride_quote::{buy_fresh, sell_ahead};
use arb::core::types::*;
use arb::core::{Core, credit_lock, ledger, ride_settled, ride_trail};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use both::both;
use chrono::{DateTime, Duration, Utc};
use multicur_ledger_common::fill;
use multicur_money_common::{d, deal, way};
use multicur_net_common::{ETHEREUM, big};
use serde_json::json;
use t533_common::{set, v};

const DEX: &str = "ethereum_dex";

async fn stand(name: &str) -> Core {
    let (core, ..) = both(name).await;
    set(&core, "exec.top_up", Scope::Global, json!(true)).await;
    core
}

fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

/// Направление с парами: покупка за `buy`, продажа за `sell`.
fn dir(from: &str, to: &str, buy: Cash, sell: Cash) -> Direction {
    Direction { buy_cash: buy, sell_cash: sell, ..way(Some(ETHEREUM.chain()), from, to) }
}

/// Сделка группы `id` едет: куплено `qty` монет.
async fn riding(core: &Core, id: &str, on: &Direction, qty: &str) -> Deal {
    let mut x = deal(id, on.clone(), vec![]);
    (x.step, x.at, x.qty, x.invested) = (Step::Transfer, on.buy_on.clone(), d(qty), d("1"));
    x.buy = Some(fill(&on.buy_on.0, &on.asset, on.buy_cash.clone(), Side::Buy, qty, "1", &[]));
    x.group = Some(Box::new(DealGroup::new(id)));
    for at in [&on.buy_on, &on.sell_on] {
        arb::core::deal_cash::learn(core, &mut x, at);
    }
    ledger::save(core, &x).await;
    board(core, on, id, Some(id.into()));
    x
}

/// Стакан продажи (покупки) пары, полученный в `at`; `raw` — уже переведён в валюту сети.
fn quote(on: &Direction, side: Side, at: DateTime<Utc>, raw: bool) -> Quote {
    let (venue, cash) = if side == Side::Sell { (&on.sell_on, &on.sell_cash) } else { (&on.buy_on, &on.buy_cash) };
    let mut q = Quote {
        venue: venue.clone(),
        asset: on.asset.clone(),
        side,
        qty: d("1"),
        fillable_qty: d("1"),
        avg_price: d("1"),
        costs: vec![],
        route: None,
        signal_route: None,
        pick: None,
        at,
        cash: cash.clone(),
        raw: None,
    };
    if raw {
        q.raw = Some(Box::new(RawQuote { cash: std::mem::take(&mut q.cash), avg_price: d("1"), cur: "USDC".into(), costs: vec![], unit: None, why: None, home: None }));
    }
    q
}

/// Идёт сделка за USDC: сделка за USDT тех же площадок — первая своей группы (фиксированная часть возврата — её), за USDC — вложенная. Отличается пара покупки — тоже другая группа.
#[test]
fn other_currency_is_other_group() {
    big(async {
        let core = stand("770-e-seat").await;
        let own = dir("bingx", "mexc", Cash::Base, usdc());
        riding(&core, "a1", &own, "10").await;
        let key = CoinKey::of(&own.asset);
        for (new, seat, group) in [
            (dir("bingx", "mexc", Cash::Base, Cash::Base), Seat::Lead, None),
            (dir("bingx", "mexc", usdc(), usdc()), Seat::Lead, None),
            (own.clone(), Seat::Join("a1".into()), Some("a1".to_string())),
        ] {
            assert_eq!(group_running(&core, &new), group, "{new:?}");
            assert_eq!(admit(&core, &new), Ok(seat), "{new:?}");
            release(&core, &key, None);
        }
        // Две группы рядом: каждая находит свою.
        let main = dir("bingx", "mexc", Cash::Base, Cash::Base);
        riding(&core, "b1", &main, "5").await;
        assert_eq!((group_running(&core, &own), group_running(&core, &main)), (Some("a1".into()), Some("b1".into())));
    });
}

/// На бирже стакан у каждой пары свой: впереди — монеты своей пары.
#[test]
fn depth_is_per_pair_on_exchange() {
    big(async {
        let core = stand("770-e-depth").await;
        let (main, other) = (dir("bingx", "mexc", Cash::Base, Cash::Base), dir("bingx", "mexc", Cash::Base, usdc()));
        assert_eq!(sell_ahead(&core, &main), Ok(d("0")));
        riding(&core, "a1", &main, "10").await;
        riding(&core, "b1", &other, "3").await;
        assert_eq!((sell_ahead(&core, &main), sell_ahead(&core, &other)), (Ok(d("10")), Ok(d("3"))));
    });
}

/// На DEX пулы общие: впереди вся группа, за что бы ни продавала новая сделка.
#[test]
fn dex_depth_is_shared() {
    big(async {
        let core = stand("770-e-dex").await;
        let token = Cash::Token(Box::new(("USDC".into(), Address::repeat_byte(7))));
        riding(&core, "a1", &dir("bingx", DEX, Cash::Base, Cash::Base), "10").await;
        riding(&core, "b1", &dir("bingx", DEX, usdc(), Cash::Base), "3").await;
        for (buy, sell) in [(Cash::Base, Cash::Base), (usdc(), Cash::Base), (Cash::Base, token)] {
            let new = dir("bingx", DEX, buy, sell);
            assert_eq!(sell_ahead(&core, &new), Ok(d("13")), "{new:?}");
        }
    });
}

/// Перегон привезёт монеты на MEXC: третья для сделки площадка — продаст в основной паре, и впереди они только у неё.
#[test]
fn moved_coins_wait_in_their_pair() {
    big(async {
        let core = stand("770-e-moved").await;
        let mut x = riding(&core, "a1", &dir("bingx", DEX, Cash::Base, Cash::Base), "10").await;
        (x.at, x.transit_to) = (v(DEX), Some(v("mexc")));
        ledger::save(&core, &x).await;
        let ahead = |cash| sell_ahead(&core, &dir("bingx", "mexc", Cash::Base, cash));
        assert_eq!((ahead(Cash::Base), ahead(usdc())), (Ok(d("10")), Ok(d("0"))));
    });
}

/// Покупка в паре USDT стакан USDC не меняла: кадра после неё ждёт только своя пара.
#[test]
fn purchase_makes_only_its_book_old() {
    big(async {
        let core = stand("770-e-buy").await;
        let (main, other) = (dir("bingx", "mexc", Cash::Base, Cash::Base), dir("bingx", "mexc", usdc(), Cash::Base));
        let bought = riding(&core, "a1", &main, "10").await.buy.unwrap().finished_at;
        let old = bought - Duration::seconds(1);
        assert!(buy_fresh(&core, &main, &quote(&main, Side::Buy, old, false)).unwrap_err().contains("ждём кадр после неё"));
        assert_eq!(buy_fresh(&core, &other, &quote(&other, Side::Buy, old, false)), Ok(()));
        assert_eq!(buy_fresh(&core, &main, &quote(&main, Side::Buy, bought + Duration::milliseconds(1), false)), Ok(()));
    });
}

/// Продали в USDT: свежий стакан USDC следа не снимает — старый стакан USDT по-прежнему не годится; свежий USDT снимает. Котировка в валюте сети пару помнит.
#[test]
fn fresh_book_of_other_currency_keeps_the_trail() {
    big(async {
        let core = stand("770-e-trail").await;
        let coin = CoinKey::of(&way(Some(ETHEREUM.chain()), "bingx", "mexc").asset);
        for (id, sold, else_) in [("a1", Cash::Base, usdc()), ("b1", usdc(), Cash::Base)] {
            for raw in [false, true] {
                let (own, other) = (dir("bingx", "mexc", Cash::Base, sold.clone()), dir("bingx", "mexc", Cash::Base, else_.clone()));
                let mut x = riding(&core, &format!("{id}{raw}"), &own, "10").await;
                (x.at, x.step) = (v("mexc"), Step::Selling);
                let sale = fill("mexc", &own.asset, sold.clone(), Side::Sell, "10", "1", &[]);
                let at = sale.finished_at;
                credit_lock::selling(&core, &x, async { Ok::<_, OpError>(sale) }).await.unwrap();
                let check = |on: &Direction, at, raw| ride_trail::check(&core, &coin, &v("mexc"), &quote(on, Side::Sell, at, raw));
                let (old, new) = (at - Duration::seconds(1), at + Duration::seconds(1));
                assert!(check(&own, old, raw).is_err(), "{id}: стакан до продажи");
                assert_eq!(check(&other, old, raw), Ok(()), "{id}: другая пара");
                assert_eq!(check(&other, new, raw), Ok(()), "{id}: другая пара, свежий");
                assert!(check(&own, old, raw).is_err(), "{id}: след на месте");
                assert_eq!(check(&own, new, raw), Ok(()), "{id}: свежий");
                assert_eq!(check(&own, old, raw), Ok(()), "{id}: след снят");
            }
        }
        assert!(core.inner.trail.lock().unwrap().is_empty());
        assert_eq!(core.inner.group_live.load(std::sync::atomic::Ordering::SeqCst), 4, "остались только идущие");
    });
}

/// Ордер в USDC в полёте держит котировку USDC, а USDT идёт своим чередом; его итог виден только своей паре. Две пары в полёте — каждая ждёт свою. Неизвестный исход держит монету целиком.
#[test]
fn order_in_flight_holds_only_its_pair() {
    big(async {
        let core = stand("770-e-flight").await;
        let (main, other) = (dir("bingx", "mexc", Cash::Base, Cash::Base), dir("bingx", "mexc", Cash::Base, usdc()));
        let mut going = vec![];
        for (id, on) in [("a1", &other), ("b1", &main)] {
            let mut x = riding(&core, id, on, "10").await;
            (x.at, x.step) = (v("mexc"), Step::Selling);
            ledger::save(&core, &x).await;
            going.push(x);
        }
        let seq = |on: &Direction| ride_settled::before(&core, on);
        let (first, second) = (seq(&main).unwrap(), seq(&other).unwrap());
        let gate = Arc::new(tokio::sync::Notify::new());
        // Счёт биржи у продаж общий: обе идут вместе.
        let start = |x: &Deal, cash: Cash| {
            let (core, x, gate) = (core.clone(), x.clone(), gate.clone());
            let sale = fill("mexc", &x.direction.asset, cash, Side::Sell, "10", "1", &[]);
            tokio::spawn(async move {
                let order = async {
                    gate.notified().await;
                    Ok::<_, OpError>(sale)
                };
                credit_lock::selling(&core, &x, order).await.unwrap()
            })
        };
        let one = start(&going[0], usdc());
        until(|| seq(&other).is_err()).await;
        let why = seq(&other).unwrap_err();
        assert!(why.contains("a1") && !why.contains("b1"), "{why}");
        assert_eq!((seq(&main), ride_settled::after(&core, &main, first)), (Ok(first), Ok(())));
        let two = start(&going[1], Cash::Base);
        until(|| seq(&main).is_err()).await;
        assert!(seq(&other).is_err());
        gate.notify_one();
        one.await.unwrap();
        assert!(seq(&other).is_ok() && seq(&main).is_err());
        assert!(ride_settled::after(&core, &other, second).unwrap_err().contains("исполнилась, пока шла котировка"));
        gate.notify_one();
        two.await.unwrap();
        assert!(ride_settled::after(&core, &main, first).unwrap_err().contains("исполнилась, пока шла котировка"));
        going[0].sale_unsure = true;
        ledger::save(&core, &going[0]).await;
        assert!(seq(&main).is_err() && seq(&other).is_err(), "исход неизвестен");
    });
}

/// Отметка ордера снимается той же парой, чем бы он ни кончился: отказ — без следа, неизвестный исход — монета целиком, отмена — как итог. На третьей площадке пара основная.
#[test]
fn order_mark_ends_in_its_pair() {
    big(async {
        let core = stand("770-e-mark").await;
        let (main, other) = (dir("bingx", "mexc", Cash::Base, Cash::Base), dir("bingx", "mexc", Cash::Base, usdc()));
        let mut x = riding(&core, "a1", &other, "10").await;
        (x.at, x.step) = (v("mexc"), Step::Selling);
        ledger::save(&core, &x).await;
        let seq = |on: &Direction| ride_settled::before(&core, on);
        let (first, second) = (seq(&main).unwrap(), seq(&other).unwrap());
        // Отказ до отправки.
        let no = OpError::not_configured("тест: отказ до отправки".into());
        credit_lock::selling(&core, &x, async { Err::<TradeResult, _>(no) }).await.unwrap_err();
        assert_eq!((seq(&main), seq(&other)), (Ok(first), Ok(second)));
        // Задача оборвалась посреди ордера: итог неизвестен ядру — счётчик своей пары.
        {
            let mut order = Box::pin(credit_lock::selling(&core, &x, std::future::pending::<Result<TradeResult, OpError>>()));
            tokio::select! {
                biased;
                _ = &mut order => unreachable!(),
                () = tokio::task::yield_now() => {}
            }
            assert!(seq(&other).is_err() && seq(&main) == Ok(first));
        }
        assert_eq!((seq(&main), seq(&other)), (Ok(first), Ok(second + 1)));
        // Монеты перегнаны на MEXC, а план был продать на DEX: ордер — в основной паре.
        let mut moved = riding(&core, "c1", &dir("bingx", DEX, Cash::Base, Cash::Base), "10").await;
        (moved.at, moved.step, moved.relays) = (v("mexc"), Step::Selling, 1);
        let mut order = Box::pin(credit_lock::selling(&core, &moved, std::future::pending::<Result<TradeResult, OpError>>()));
        tokio::select! {
            biased;
            _ = &mut order => unreachable!(),
            () = tokio::task::yield_now() => {}
        }
        assert!(seq(&main).is_err() && seq(&other).is_ok());
        drop(order);
        // Неизвестный исход держит монету целиком.
        let lost = OpError { code: Some(ErrorCode::OutcomeUnknown), sent: true, ..OpError::not_configured("тест: ответ потерян".into()) };
        credit_lock::selling(&core, &x, async { Err::<TradeResult, _>(lost) }).await.unwrap_err();
        assert!(seq(&main).is_err() && seq(&other).is_err());
    });
}

async fn until(f: impl Fn() -> bool) {
    let wait = async {
        while !f() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), wait).await.expect("ждали 20 с");
}
