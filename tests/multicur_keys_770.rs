//! Файл: tests/multicur_keys_770.rs
//! Что делает: решение 770, П0.3 — валюта пары в ключах карт: две пары одной монеты на одной бирже не затирают друг другу
//! стакан, правила, подтверждение тихой пары, снимок для ордера, ряд σ и место в очереди кадров.
//! Кто вызывает: cargo test. От чего зависит: arb::core, arb::gateway, tests/multicur_twin_common, tests/deod_661_common.
//! Проверка механизма, не запись: числа составлены. Настройки: ставит стенд.

mod deod_661_common;
mod multicur_twin_common;

use std::sync::Arc;

use arb::core::ask::own_best;
use arb::core::exec_book;
use arb::core::market_state::MarketState;
use arb::core::types::*;
use arb::core::vol::Volatility;
use arb::gateway::core_out_book::{BookOut, Fed, invalidated};
use arb::gateway::events::{MarketEvent, SpotPairState};
use chrono::{Duration, Utc};
use rust_decimal::Decimal;
use serde_json::json;

use deod_661_common::{COIN, asset, big, d, level, stand, v};
use multicur_twin_common::{ID, Twin, book, usdc};

/// Лучшая цена покупателей пары в памяти рынка.
fn best(m: &MarketState, cash: &Cash) -> Option<Decimal> {
    own_best(m, &v(ID), COIN, cash, Side::Sell).map(|p| p.get())
}

fn two_books() -> MarketState {
    let mut m = MarketState::default();
    m.apply(MarketEvent::Book(book(&Cash::Base, "1")));
    m.apply(MarketEvent::Book(book(&usdc(), "2")));
    m
}

fn lost(cash: Cash) -> MarketEvent {
    MarketEvent::Invalidated { venue: v(ID), ticker: COIN.into(), address: None, cash }
}

/// Правила пары; торгуется ли через API.
fn rules(cash: Cash, step: &str, open: bool) -> SpotPairState {
    SpotPairState { step_size: d(step), api_buy: open, api_sell: open, cash, ..deod_661_common::pair(None) }
}

fn pairs(tickers: Vec<String>, pairs: Vec<SpotPairState>) -> MarketEvent {
    MarketEvent::SpotPairs { venue: v(ID), tickers, pairs, loaded_at: Utc::now(), cut: vec![] }
}

#[test]
fn two_books_do_not_overwrite() {
    let m = two_books();
    assert_eq!((best(&m, &Cash::Base), best(&m, &usdc())), (Some(d("1")), Some(d("2"))));
}

#[test]
fn invalidated_drops_one_pair() {
    let mut m = two_books();
    m.apply(lost(usdc()));
    assert_eq!((best(&m, &Cash::Base), best(&m, &usdc())), (Some(d("1")), None));
    // Событие прежней сборки — без валюты: основная пара.
    let mut m = two_books();
    m.apply(serde_json::from_value(json!({"Invalidated": {"venue": ID, "ticker": COIN, "address": null}})).unwrap());
    assert_eq!((best(&m, &Cash::Base), best(&m, &usdc())), (None, Some(d("2"))));
    let text = serde_json::to_string(&lost(Cash::Base)).unwrap();
    assert!(!text.contains("cash"), "запись одной валюты прежняя: {text}");
}

#[test]
fn rules_are_per_pair() {
    let mut m = MarketState::default();
    m.apply(pairs(vec![COIN.into()], vec![rules(Cash::Base, "1", true), rules(usdc(), "10", true)]));
    let step = |c: &Cash| m.pair(&v(ID), COIN, c).map(|p| p.step_size);
    assert_eq!((step(&Cash::Base), step(&usdc())), (Some(d("1")), Some(d("10"))));
    // Пара в другой валюте закрыта — основная торгуется.
    m.apply(pairs(vec![COIN.into()], vec![rules(Cash::Base, "1", true), rules(usdc(), "10", false)]));
    assert!(m.spot_pair(&v(ID), COIN, &Cash::Base) && !m.spot_pair(&v(ID), COIN, &usdc()));
}

#[test]
fn pairs_event_replaces_all_currencies_at_once() {
    let mut m = MarketState::default();
    m.apply(pairs(vec![COIN.into()], vec![rules(Cash::Base, "1", true), rules(usdc(), "1", true)]));
    assert!(m.spot_pair(&v(ID), COIN, &Cash::Base) && m.spot_pair(&v(ID), COIN, &usdc()));
    m.apply(pairs(vec![], vec![rules(usdc(), "1", true)]));
    assert!(!m.spot_pair(&v(ID), COIN, &Cash::Base) && m.pair(&v(ID), COIN, &Cash::Base).is_none());
    assert!(m.spot_pair(&v(ID), COIN, &usdc()) && m.pair(&v(ID), COIN, &usdc()).is_some());
}

#[test]
fn quiet_pair_is_per_currency() {
    let mut m = two_books();
    m.set_quiet(&v(ID), COIN, &usdc(), 42);
    assert_eq!((m.quiet_until(&v(ID), COIN, &usdc()), m.quiet_until(&v(ID), COIN, &Cash::Base)), (Some(42), None));
}

/// Две неподвижные цены пар (1 и 0,9996) в одном ряду дали бы σ > 0.
#[test]
fn sigma_of_two_flat_prices_is_zero() {
    let (mut vol, start) = (Volatility::default(), Utc::now() - Duration::minutes(5));
    let (at, to) = (v(ID), v("bsc_dex"));
    for i in 0..20 {
        let t = start + Duration::seconds(i * 10);
        let (cash, p) = if i % 2 == 0 { (Cash::Base, "1") } else { (usdc(), "0.9996") };
        vol.sample(&at, &asset(), &cash, Side::Sell, &to, d(p), t, Some(60));
    }
    for cash in [Cash::Base, usdc()] {
        let got = vol.measure(&at, &asset(), &cash, Side::Sell, &to, 60, Utc::now()).unwrap();
        assert_eq!(got, (Decimal::ZERO, 0), "{cash:?}");
    }
}

/// Канал ядра полон: ждущий кадр одной пары не заменяется кадром другой, «недостоверно» снимает только свой.
#[test]
fn kept_frame_of_other_pair_survives() {
    big(async {
        let s = stand("770-queue", level("1", "1")).await;
        s.set("venue.book_events_keep", Some(ID), json!(true)).await;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<MarketEvent>(1);
        let deps = &s.core.inner.deps;
        let out = BookOut::new(&tx, v(ID), &deps.settings, &deps.journal);
        assert_eq!(out.book(&tx, book(&Cash::Base, "1")), Fed::Sent);
        for (cash, p) in [(Cash::Base, "3"), (usdc(), "4"), (Cash::Base, "5")] {
            assert_eq!(out.book(&tx, book(&cash, p)), Fed::Kept);
        }
        invalidated(&tx, v(ID), COIN, &usdc());
        let mut got = vec![];
        for _ in 0..3 {
            got.push(match rx.recv().await.unwrap() {
                MarketEvent::Book(b) => (b.cash, Some(b.bids[0].price)),
                MarketEvent::Invalidated { cash, .. } => (cash, None),
                x => panic!("{x:?}"),
            });
        }
        assert_eq!(got, [(Cash::Base, Some(d("1"))), (usdc(), None), (Cash::Base, Some(d("5")))]);
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err(), "кадр снятой пары не пришёл");
    });
}

/// Лучшая цена стакана для ордера — он обязан быть снимком REST.
async fn order_price(core: &arb::core::Core, cash: &Cash) -> Decimal {
    let b = exec_book::book(core, &v(ID), &asset(), cash, Side::Sell).await.unwrap();
    assert!(b.rest, "стакан — снимок REST");
    b.snap.own().unwrap().rows(Side::Sell)[0].price
}

/// Стакан потока устарел: снимок REST для ордера у каждой пары свой, забывается тоже свой.
#[test]
fn order_book_key_has_currency() {
    big(async {
        let s = stand("770-order-book", level("1", "1")).await;
        let twin = Twin::default();
        s.core.inner.deps.gw.register(Arc::new(twin.clone())).await;
        s.set("venue.book_stale_ms", Some(ID), json!(60_000)).await;
        twin.set(&Cash::Base, "1");
        twin.set(&usdc(), "2");
        for _ in 0..2 {
            assert_eq!((order_price(&s.core, &Cash::Base).await, order_price(&s.core, &usdc()).await), (d("1"), d("2")));
        }
        let asked = || (twin.asked("rest", &Cash::Base), twin.asked("rest", &usdc()));
        assert_eq!(asked(), (1, 1), "повтор — из памяти своей пары");
        exec_book::forget(&s.core, &v(ID), &asset(), &usdc(), Side::Sell);
        order_price(&s.core, &Cash::Base).await;
        order_price(&s.core, &usdc()).await;
        assert_eq!(asked(), (1, 2), "забыт снимок только своей пары");
    });
}
