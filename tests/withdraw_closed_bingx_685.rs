//! Файл: tests/withdraw_closed_bingx_685.rs
//! Что делает: решение 685 — срок закрытия вывода BingX виден ядру через контракт. Настоящий адаптер и транспорт, локальный сервер;
//! текст 100410 записан (tests/data/bingx_100410_2026-12-26, строка 1 — путь вывода; строка 2 — путь баланса), HTTP-статусы и Retry-After —
//! проверка механизма. Один тест на файл: паузы и блокировки — общие на процесс.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bingx, arb::gateway::registry, стенд bingx_rate_common.

mod bingx_rate_common;

use std::sync::Arc;
use std::time::Duration;

use arb::core::types::VenueId;
use arb::gateway::registry::Registry;
use arb::venues::bingx::errors::Op;
use arb::venues::bingx::{Bingx, rest};
use bingx_rate_common::*;
use reqwest::Method;

const WITHDRAW: &str = "/openApi/wallets/v1/capital/withdraw/apply";
const BALANCE: &str = "/openApi/spot/v1/account/balance";
const QUERY: &str = "/openApi/spot/v1/trade/query";

#[tokio::test]
async fn the_term_is_seen_through_the_contract() {
    let (ctx, srv) = start("closed").await;
    let id = VenueId("bingx".into());
    let gw = Registry::new();
    assert!(gw.now(&id).is_none(), "не подключена");
    gw.register(Arc::new(Bingx::new(ctx.clone()))).await;
    let closed = || gw.now(&id).unwrap().withdraw_closed();
    assert_eq!(closed(), None);

    // Закрыт другой путь (баланс) — вывод открыт.
    srv.on(BALANCE, vec![(200, None, recorded(2))]);
    get(&ctx, BALANCE).await.unwrap_err();
    assert_eq!(closed(), None, "чужой путь");

    // 418 закрывает всю биржу, продажу тоже, и срок не ограничен: это не «закрыт вывод».
    srv.on(QUERY, vec![(418, Some(2), "{}".into())]);
    get(&ctx, QUERY).await.unwrap_err();
    assert_eq!(closed(), None, "пауза всей биржи");
    tokio::time::sleep(Duration::from_millis(2_100)).await;

    // 429 пути вывода, затем записанный отказ 26.12.2026.
    srv.on(WITHDRAW, vec![(429, Some(2), "{}".into()), (200, None, recorded(1))]);
    let send = || rest::signed(&ctx, Method::POST, WITHDRAW, vec![], Op::Withdraw);
    send().await.unwrap_err();
    let left = closed().unwrap().left;
    assert!(left > Duration::ZERO && left <= Duration::from_secs(2), "{left:?}");
    until(|| closed().is_none()).await;
    send().await.unwrap_err();
    let c = closed().unwrap();
    assert!((280..=305).contains(&c.left.as_secs()), "{:?}", c.left);
    // Цена проверки, которую withdraw_block::check делает на каждом расчёте: реестр и два замка адаптера. Только замер, отладочная сборка.
    let (n, t0) = (100_000u32, std::time::Instant::now());
    let shut = (0..n).filter(|_| closed().is_some()).count();
    let line = format!("685 проверка закрытого вывода: {} нс\n", t0.elapsed().as_nanos() / u128::from(n));
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let _ = std::io::Write::write_all(&mut std::io::stderr(), line.as_bytes());
    assert_eq!(shut, n as usize);
    assert_eq!(c.gap, Duration::from_secs(1), "лимит пути — 2 запроса в секунду");
}
