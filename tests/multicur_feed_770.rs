//! Файл: tests/multicur_feed_770.rs
//! Что делает: решение 770, П0.3 — надзор потока (контракт 9.6: свежесть, версия, подтверждение и его снятие, переподписка, стакан из
//! REST, граница продажи) работает по паре: у монеты две пары в одном соединении, действие с одной не трогает другую. Сторож —
//! настоящий core/feed_watch.rs run на живом ядре.
//! Кто вызывает: cargo test. От чего зависит: arb::core, arb::gateway::feed_reg, tests/multicur_twin_common, tests/deod_661_common.
//! Проверка механизма, не запись: ответы биржи составлены. Настройки: ставит тест.

mod deod_661_common;
mod multicur_twin_common;

use std::sync::Arc;
use std::time::Duration;

use arb::core::ask::{Ask, own_best};
use arb::core::feed_rest_ref::RestBook;
use arb::core::types::*;
use arb::gateway::contract::Venue;
use arb::gateway::events::MarketEvent;
use arb::gateway::feed_health::{BookPrint, Cmd};
use rust_decimal::Decimal;
use serde_json::json;

use deod_661_common::{COIN, Stand, asset, big, d, level, stand, v};
use multicur_twin_common::{ID, STALE, Twin, book, now, pair, usdc};

const BASE: Cash = Cash::Base;

/// Живое ядро с биржей двух пар и настройками сторожа (мс — короткие, чтобы тест шёл секунды).
async fn watched(name: &str) -> (Stand, Twin) {
    let (s, twin) = (stand(name, level("1", "1")).await, Twin::default());
    s.core.inner.deps.gw.register(Arc::new(twin.clone())).await;
    twin.set(&BASE, "1");
    twin.set(&usdc(), "2");
    for (k, x) in [
        ("venue.book_stale_ms", STALE),
        ("venue.pair_dead_mult", 2),
        ("feed.stale_after_ms", 60_000),
        ("venue.feed_warmup_ms", 1),
        ("venue.pair_resub_attempts", 3),
        ("venue.pair_resub_interval_ms", 500),
        ("venue.pair_resub_pause_ms", 60_000),
        ("venue.conn_dead_pct", 100),
        ("venue.conn_reconnect_min_ms", 60_000),
        ("venue.conn_reconnect_max_per_hour", 1),
        ("venue.quiet_confirm_min_ms", 5_000),
        ("venue.quiet_confirm_max_per_s", 10),
    ] {
        s.set(k, Some(ID), json!(x)).await;
    }
    (s, twin)
}

/// Кадр обеих пар с номером книги 5; на бирже у USDC книга та же, у основной — новее. Сторож идёт, пока `done` не верно.
async fn watch(s: &Stand, twin: &Twin, done: impl Fn() -> bool) {
    let (ws, _cmd) = twin.connect();
    twin.0.ids.lock().unwrap().extend([(usdc(), 5), (BASE, 9)]);
    for cash in [BASE, usdc()] {
        ws.frame_ver(COIN, &cash, Some(5), None);
    }
    let task = tokio::spawn(arb::core::feed_watch::run(s.core.clone(), v(ID)));
    for _ in 0..200 {
        if done() {
            break;
        }
        ws.alive();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    task.abort();
    assert!(done(), "за 10 с сторож не дошёл до проверяемого: {:?}", twin.0.calls.lock().unwrap());
}

fn last(twin: &Twin, cash: &Cash) -> Option<i64> {
    let h = twin.0.feed.health_for(false, true, true, Some(("market-1", &pair(cash))));
    assert_eq!(h.conns[0].pairs.len(), 1, "ответ — об одной паре");
    h.conns[0].pairs[0].last_ms
}

#[test]
fn health_of_one_pair_keeps_other() {
    let twin = Twin::default();
    let (ws, _cmd) = twin.connect();
    ws.frame(COIN, &usdc());
    assert!(last(&twin, &usdc()).is_some() && last(&twin, &BASE).is_none(), "кадр — только своей паре");
    assert!(twin.0.feed.missing_book(COIN, &BASE).contains("первый кадр"));
    let all = twin.feed_health().unwrap();
    let names: Vec<String> = all.conns[0].pairs.iter().map(|p| p.pair.to_string()).collect();
    assert_eq!(names, [COIN.to_string(), format!("{COIN}/USDC")]);
}

#[tokio::test]
async fn resubscribe_of_one_pair_keeps_other() {
    let twin = Twin::default();
    let (ws, mut cmd) = twin.connect();
    let since = |cash: &Cash| {
        let h = twin.0.feed.health_for(false, true, true, Some(("market-1", &pair(cash))));
        h.conns[0].pairs[0].since_ms
    };
    let before = since(&BASE);
    tokio::time::sleep(Duration::from_millis(5)).await;
    twin.resubscribe_pair("market-1", &pair(&usdc())).await.unwrap();
    let Some(Cmd::Resub(on)) = cmd.recv().await else { panic!("команды нет") };
    assert_eq!(on, pair(&usdc()));
    ws.resubscribed(&on.ticker, on.cash());
    assert!(since(&usdc()) > before, "прогрев переподписанной начат заново");
    assert_eq!(since(&BASE), before);
}

#[test]
fn version_of_one_pair_keeps_other() {
    big(async {
        let (s, twin) = watched("770-version").await;
        let t = twin.clone();
        watch(&s, &twin, move || t.asked("version", &BASE) > 0 && t.asked("version", &usdc()) > 0).await;
    });
}

#[test]
fn confirm_of_one_pair_keeps_other() {
    big(async {
        let (s, twin) = watched("770-confirm").await;
        let t = twin.clone();
        watch(&s, &twin, move || t.asked("confirm", &usdc()) > 0 && t.asked("resub", &BASE) > 0).await;
        assert_eq!((twin.asked("confirm", &BASE), twin.asked("resub", &usdc())), (0, 0));
        let m = s.core.inner.market.read().unwrap();
        assert!(m.quiet_until(&v(ID), COIN, &usdc()).unwrap() > now());
        assert_eq!(m.quiet_until(&v(ID), COIN, &BASE).unwrap_or(0), 0);
    });
}

#[test]
fn unconfirm_of_one_pair_keeps_other() {
    big(async {
        let (s, twin) = watched("770-unconfirm").await;
        let far = now() + 3_600_000;
        for cash in [BASE, usdc()] {
            twin.0.until.lock().unwrap().insert(cash.clone(), far);
            s.core.inner.market.write().unwrap().set_quiet(&v(ID), COIN, &cash, far);
        }
        let t = twin.clone();
        watch(&s, &twin, move || t.asked("unconfirm", &BASE) > 0).await;
        assert_eq!(twin.asked("unconfirm", &usdc()), 0);
        assert_eq!(twin.0.until.lock().unwrap()[&BASE], 0);
        let m = s.core.inner.market.read().unwrap();
        assert_eq!(m.quiet_until(&v(ID), COIN, &BASE), Some(0));
        assert!(m.quiet_until(&v(ID), COIN, &usdc()).unwrap() > now());
    });
}

#[test]
fn rest_book_of_one_pair_keeps_other() {
    big(async {
        let (s, twin) = watched("770-rest").await;
        for (cash, p) in [(BASE, "1"), (usdc(), "2")] {
            let mut old = book(&cash, p);
            old.received_at -= chrono::Duration::seconds(10);
            s.core.inner.market.write().unwrap().apply(MarketEvent::Book(old));
        }
        let x = book(&usdc(), "3");
        let b = RestBook { levels: BookPrint { bids: x.bids, asks: x.asks }, sent_ms: now() - 5, recv_ms: now() };
        arb::core::feed_rest_book::install(&s.core, &v(ID), &twin, &pair(&usdc()), &b).await.unwrap();
        let m = s.core.inner.market.read().unwrap();
        let best = |cash: &Cash| own_best(&m, &v(ID), COIN, cash, Side::Sell).unwrap().get();
        assert_eq!((best(&BASE), best(&usdc())), (d("1"), d("3")));
        assert_eq!((twin.asked("rest_book", &BASE), twin.asked("rest_book", &usdc())), (0, 1));
    });
}

/// Адаптер второй пары не знает и вернул стакан в основной валюте: отказ с причиной, стаканы обеих пар целы.
#[test]
fn rest_book_of_other_currency_is_refused() {
    big(async {
        let (s, twin) = watched("770-rest-other").await;
        for (cash, p) in [(BASE, "1"), (usdc(), "2")] {
            let mut old = book(&cash, p);
            old.received_at -= chrono::Duration::seconds(10);
            s.core.inner.market.write().unwrap().apply(MarketEvent::Book(old));
        }
        twin.0.only_base.store(true, std::sync::atomic::Ordering::SeqCst);
        let x = book(&usdc(), "3");
        let b = RestBook { levels: BookPrint { bids: x.bids, asks: x.asks }, sent_ms: now() - 5, recv_ms: now() };
        let why = arb::core::feed_rest_book::install(&s.core, &v(ID), &twin, &pair(&usdc()), &b).await.unwrap_err();
        assert!(why.contains(&format!("{COIN}/USDC")) && why.contains("другой валюты"), "{why}");
        let m = s.core.inner.market.read().unwrap();
        let best = |cash: &Cash| own_best(&m, &v(ID), COIN, cash, Side::Sell).unwrap().get();
        assert_eq!((best(&BASE), best(&usdc())), (d("1"), d("2")));
    });
}

#[tokio::test]
async fn band_of_one_pair_keeps_other() {
    let twin = Twin::default();
    twin.0.floor.lock().unwrap().extend([(BASE, "0.9"), (usdc(), "1.8")]);
    for (cash, min) in [(BASE, "0.9"), (usdc(), "1.8")] {
        let got = Ask::of_coin(&twin, asset(), &cash, None).floor_of().await.unwrap().unwrap();
        assert_eq!(got.limit_min, Some(d(min)));
    }
}

/// Тихая X-USDC подтверждена, X-USDT мертва: направление с USDC считается, с основной валютой — нет.
#[test]
fn confirmed_usdc_leaves_usdt_dead() {
    big(async {
        let (s, twin) = watched("770-dead").await;
        let t = twin.clone();
        watch(&s, &twin, move || t.asked("confirm", &usdc()) > 0 && t.asked("resub", &BASE) > 0).await;
        // Сторож спрашивает биржу до срока свежести: ждём, пока кадры обеих пар устареют.
        tokio::time::sleep(Duration::from_millis(STALE as u64 + 100)).await;
        let mut way = Direction { asset: asset(), buy_on: v("bsc_dex"), sell_on: v(ID), buy_cash: BASE, sell_cash: usdc() };
        assert_eq!(Ask::of(&twin, asset(), &way, true).price_own(Side::Sell, Decimal::ONE).await.unwrap().avg_price, d("2"));
        way.sell_cash = BASE;
        assert!(Ask::of(&twin, asset(), &way, true).price(Side::Sell, Decimal::ONE).await.is_err(), "мёртвая пара цены не даёт");
    });
}
