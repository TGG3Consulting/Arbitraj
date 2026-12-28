//! Файл: tests/asleep_wired_694.rs
//! Что проверяет: решение 694 — новое действительно подключено: живая сессия (pools/session.rs) сама пересматривает спящих после чтения
//! каждым блоком, подписка на рынок (pools/market.rs) сама поднимает круг, а у вселенной DEX ↔ DEX нет ни того, ни другого, и сбой
//! чтения при пробуждении она встречает, как раньше.
//!
//! Пулы — запись market_asleep_2026-12; составлено: снятая пауза Lista и DPP без остатков. Кто вызывает: cargo test. От чего
//! зависит: tests/asleep_common.

mod asleep_common;
mod route_common;

use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::mpsc;

use arb::core::types::Asset;
use arb::venues::bsc_dex::pools::{admit, asleep_judge, asleep_lap, market, session, universe_pools};
use asleep_common::{HEAD, USDT, dpp, drained, found, lista_pool, on_bot_stack, stand};

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..1000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались за 10 с: {what}");
}

#[test]
fn a_live_session_wakes_a_pool_read_every_block() {
    on_bot_stack(async {
        let s = stand().await;
        let e = lista_pool();
        let r = e.pool.reference.clone();
        let (p, mut pools) = (s.p.clone(), vec![found(&e)]);
        let t = tokio::spawn(async move {
            let _ = session::run(&p, "пачка", &mut pools, &mut None).await;
        });
        until("приём пула на паузе", || s.p.reg.entry(&r).is_some_and(|e| e.asleep && e.valid)).await;
        // Новая голова на паузе — прочитан и спит. Пул виден в реестре раньше, чем сессия начинает слушать блоки
        // (session.rs events): блок из этого зазора она не увидит. В сети блоки идут один за другим — и здесь так же.
        let mut at = HEAD;
        while s.entry(&r).synced_block == HEAD {
            assert!(at < HEAD + 100, "не дождались за 10 с: чтение блока");
            at += 1;
            s.head(at);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(s.entry(&r).asleep, "пул на паузе проснулся");
        s.unpause(&r);
        s.head(at + 1);
        until("пробуждение", || s.p.reg.entry(&r).is_some_and(|e| !e.asleep && e.valid)).await;
        t.abort();
    });
}

#[test]
fn the_market_starts_the_lap() {
    on_bot_stack(async {
        let s = stand().await;
        for (n, v) in [("dex.pools_per_sub", json!(50)), ("bsc.blocks_poll_ms", json!(200)), (asleep_lap::EVERY, json!(1))] {
            s.set(n, v).await;
        }
        let usdt = Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) };
        let got = market::subscribe(&s.p, &s.parts.scanned, &s.parts.wake, vec![usdt]).await;
        let tasks = got.unwrap_or_else(|e| panic!("подписка: {}", e.message));
        s.p.reg.put(drained(dpp(1)));
        let from = Instant::now();
        while s.laps().await.is_empty() {
            assert!(from.elapsed() < Duration::from_secs(10), "круг не идёт");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        for t in tasks {
            t.abort();
        }
    });
}

#[test]
fn the_universe_has_neither() {
    on_bot_stack(async {
        let mut s = stand().await;
        s.set("dex_dex.universe_rps", json!(100_000)).await;
        s.set(asleep_lap::EVERY, json!(1)).await;
        let u = s.parts.universe();
        let (out, _events) = mpsc::channel(4096);
        s.p = universe_pools::build(&s.parts, &u, out, None);
        s.head(HEAD);
        let mut e = dpp(1);
        e.synced_block = HEAD;
        s.p.reg.put(e.clone());
        let (mut g, mut m, _review) = s.batch(std::slice::from_ref(&e)).await;

        asleep_judge::look(&s.p, &m, HEAD).await;
        assert!(s.p.reg.depth().held().risen().take([&e.pool.reference].into_iter()).is_empty());
        s.net.refuse(1);
        assert!(admit::wake(&s.p, &mut g, &mut m, 0, HEAD).await.is_ok());
        assert!(!m.deep[0] && m.missing.is_empty() && g.full.is_none(), "сбой чтения у вселенной — пул спит дальше");

        let tasks = universe_pools::spawn(&s.p, &u, false);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(s.laps().await.is_empty(), "круг рынка идёт по вселенной");
        for t in tasks {
            t.abort();
        }
    });
}
