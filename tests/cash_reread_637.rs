//! Файл: tests/cash_reread_637.rs
//! Что делает: решение 637 — касса DEX ↔ DEX (place_cash.rs run, place_cash_seen.rs) не теряет перевод, если перечтение
//! не удалось. Одна площадка и один кошелёк, по порядку:
//! - монета прочитана нулём, пришёл Transfer, пачка упала — на следующей голове читается снова, остаток виден; дальше без
//!   перевода не читается. До 637 перевод терялся вместе с пачкой: второго запроса не было, и этот шаг падал;
//! - шаг вышел до запроса (dex.multicall3 не задана) — перевод ждёт настройки (до 637 терялся);
//! - Transfer, пришедший, пока узел отвечает на прошлый, — ещё одно чтение;
//! - dex_dex.enabled = нет — запросов нет, перевод ждёт включения.
//!
//! Площадка, узел и записанные остатки — tests/cash_637_common.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/cash_637_common, tests/route_common, arb::venues::bsc_dex::place_cash.

mod cash_637_common;
mod route_common;

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use alloy_primitives::U256;
use serde_json::json;

use arb::venues::bsc_dex::place_cash;

use cash_637_common::*;

#[tokio::test]
async fn transfer_waits_until_it_is_read() {
    let (zero, full) = recorded();
    let node = Node::default();
    node.set(&zero);
    let p = place(&node, &[USDT], 100).await;
    let cash = p.universe().cash;
    let have = HashMap::from([(USDT, U256::from_be_slice(&full))]);
    let transfer = || place_cash::seen("bsc_dex", OWNER, USDT);

    p.heads.observe(1);
    until("первое чтение", || cash.due(&[OWNER], &[USDT], &Default::default()).is_empty()).await;
    assert!(cash.held().is_empty() && node.asked() == 1);
    // Пачка упала — перевод ждёт следующей головы.
    transfer();
    node.set(&full);
    node.fail.store(true, Ordering::SeqCst);
    p.heads.observe(2);
    until("пачка упала", || node.asked() == 2).await;
    tokio::time::sleep(QUIET).await;
    assert!(cash.held().is_empty());
    p.heads.observe(3);
    until("остаток виден после повтора", || cash.held() == have).await;
    p.heads.observe(4);
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.asked(), 3, "прочитанная пара без перевода читается снова");
    // Шаг вышел до запроса.
    node.set(&zero);
    set(&p, "dex.multicall3", None).await;
    transfer();
    p.heads.observe(5);
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.asked(), 3);
    set(&p, "dex.multicall3", Some(json!(MC))).await;
    p.heads.observe(6);
    until("перевод дождался настройки", || cash.held().is_empty()).await;
    assert_eq!(node.asked(), 4);
    // Перевод пришёл, пока узел отвечает на прошлый: ответ с нулём, потом чтение ещё раз.
    transfer();
    node.hold.store(true, Ordering::SeqCst);
    p.heads.observe(7);
    until("запрос на узле", || node.asked() == 5).await;
    node.set(&full);
    transfer();
    node.go.notify_one();
    tokio::time::sleep(QUIET).await;
    assert!(cash.held().is_empty(), "ответ — на миг запроса");
    p.heads.observe(8);
    until("второй перевод прочитан", || cash.held() == have).await;
    assert_eq!(node.asked(), 6);
    // Выключено — запросов нет, перевод ждёт.
    set(&p, "dex_dex.enabled", Some(json!(false))).await;
    transfer();
    node.set(&zero);
    p.heads.observe(9);
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.asked(), 6);
    set(&p, "dex_dex.enabled", Some(json!(true))).await;
    p.heads.observe(10);
    until("перевод прочитан после включения", || cash.held().is_empty()).await;
}
