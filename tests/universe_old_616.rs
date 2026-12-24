//! Файл: tests/universe_old_616.rs
//! Что делает: решение 616, правки критики — обход старых пулов (pools/universe_old.rs, universe_import.rs) на записи
//! полного обхода Camelot V4 (40 пулов, 2820 номеров):
//! - 616-1: обрыв посреди обхода, всё полученное из канала потеряно (память сеанса) — после перезапуска все 40 пулов
//!   в uni_sleep, ни один не пропал;
//! - 616-2: обход ждёт первый проход волн; пустой кусок шлёт, только когда волны не идут; настройка изменилась ВО ВРЕМЯ
//!   обхода — следующий обход идёт без нового изменения;
//! - dex.position_manager сняли во время обхода — обход вида встал на следующей пачке.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, universe_npm_common}, arb::venues::bsc_dex::pools.

mod route_common;
mod universe_npm_common;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::time::timeout;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_store::{self as store, SRC_IMPORT, UniPool};
use arb::venues::bsc_dex::pools::{universe_import, universe_old, universe_wave2::Fails, universe_waves::Cfg};

const LIMIT: Duration = Duration::from_secs(60);

/// Настройки прохода: пачка 10 номеров — отступ перезапуска (18 пачек) меньше пути до обрыва. Ошибок нет.
fn cfg() -> Cfg {
    Cfg { mc: universe_npm_common::MC.parse().unwrap(), batch: 10 }
}

/// Обход в задаче; канал — на один кусок. Возвращает: задачу и канал. Ошибок нет.
fn walk(p: &Parts) -> (tokio::task::JoinHandle<()>, mpsc::Receiver<Vec<UniPool>>) {
    let (tx, rx) = mpsc::channel(1);
    let (ctx, u) = (p.ctx.clone(), p.universe());
    let t = tokio::spawn(async move {
        let mut fails = Fails::default();
        universe_import::run(&ctx, &u, &cfg(), 7, (&tx, &Notify::new()), &mut fails).await;
        assert!(fails.0.is_none(), "{:?}", fails.0);
    });
    (t, rx)
}

/// Следующий кусок. Паника — канал закрыт или срок.
async fn chunk(rx: &mut mpsc::Receiver<Vec<UniPool>>) -> Vec<UniPool> {
    timeout(LIMIT, rx.recv()).await.expect("срок").expect("канал закрыт")
}

/// Место обхода. Ошибок нет.
async fn place(p: &Parts) -> u64 {
    store::last(&p.ctx, "camelot-v4", SRC_IMPORT).await.unwrap().unwrap_or(0)
}

#[tokio::test]
async fn restart_in_the_middle_loses_no_pool() {
    let (p, r, _) = universe_npm_common::stand(route_common::ctx().await).await;
    let (t, mut rx) = walk(&p);
    let mut keys = HashSet::new();
    for _ in 0..9 {
        keys.extend(chunk(&mut rx).await.iter().map(|x| x.sleep_key()));
    }
    // Обрыв: полученное из канала нигде, кроме базы, не осталось.
    t.abort();
    let _ = t.await;
    drop(rx);
    let at = place(&p).await;
    assert!(at > 900 && at < r["last"].as_u64().unwrap(), "обрыв не посреди обхода: {at}");
    let before = store::sleeping(&p.ctx, keys.iter().cloned().collect()).await.unwrap();
    assert_eq!(before.len(), keys.len(), "полученное до обрыва — в базе");

    let (t, mut rx) = walk(&p);
    let mut again = HashSet::new();
    while let Some(part) = timeout(LIMIT, rx.recv()).await.expect("срок") {
        again.extend(part.iter().map(|x| x.sleep_key()));
    }
    t.await.unwrap();
    assert!(!keys.is_subset(&again), "начало обхода второй раз не читалось — иначе проверка пустая");
    keys.extend(again);
    assert_eq!(keys.len() as u64, r["pools"].as_u64().unwrap());
    let all = store::sleeping(&p.ctx, keys.iter().cloned().collect()).await.unwrap();
    assert_eq!(all.len(), keys.len(), "после перезапуска в базе — все пулы");
}

#[tokio::test]
async fn walk_yields_to_waves_and_sees_change_made_while_walking() {
    let (p, _, asked) = universe_npm_common::stand(route_common::ctx().await).await;
    let (tx, mut rx) = mpsc::channel(1);
    let turn = Arc::new(universe_old::Turn::default());
    let first = turn.clone().lock_owned().await;
    let (ctx, u, own) = (p.ctx.clone(), p.universe(), turn.clone());
    let t = tokio::spawn(async move { universe_old::run(&ctx, &u, &cfg(), (&tx, &Notify::new()), &own).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0, "первый проход волн впереди");
    drop(first);

    let mut n = chunk(&mut rx).await.len();
    assert!(n > 0);
    // Волны пошли снова и настройка изменилась — обход посередине: он идёт дальше, а пустой кусок ждёт волн.
    let waves = turn.clone().lock_owned().await;
    universe_npm_common::set(&p, "dex.verify_retry_s", Scope::Venue("bsc_dex".into()), json!(3600)).await;
    while n < 40 {
        n += chunk(&mut rx).await.len();
    }
    assert!(timeout(Duration::from_millis(500), rx.recv()).await.is_err(), "пустой кусок — не во время волн");
    drop(waves);
    assert!(chunk(&mut rx).await.is_empty());
    // Изменение было во время обхода — второй обход идёт сам (отступ на пачки перезапуска).
    assert!(!chunk(&mut rx).await.is_empty(), "изменение во время обхода потеряно");
    t.abort();
}

#[tokio::test]
async fn removed_manager_stops_the_walk() {
    let (p, r, _) = universe_npm_common::stand(route_common::ctx().await).await;
    let (t, mut rx) = walk(&p);
    chunk(&mut rx).await;
    let dex = Scope::Dex("camelot-v4".into());
    p.ctx.settings.set("dex.position_manager", dex, None::<Value>, "тест").await.unwrap();
    while timeout(LIMIT, rx.recv()).await.expect("срок").is_some() {}
    t.await.unwrap();
    assert!(place(&p).await < r["last"].as_u64().unwrap() / 2, "обход не остановился");
    let note = p.universe().status().import.unwrap();
    assert!(note.contains("camelot-v4: обход остановлен на номере"), "{note}");
}
