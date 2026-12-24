//! Файл: tests/cash_batches_637.rs
//! Что делает: решение 637 — касса DEX ↔ DEX (place_cash.rs step), пачка — одна монета, монет четыре:
//! - пачка первой монеты падает всегда — остальные всё равно прочитаны, её пара спрашивается на каждой голове одна, причина
//!   — в журнале один раз. Если бы сбой останавливал шаг, остальные ждали бы её вечно;
//! - balanceOf монеты с остатком откатился в удачной пачке — остаток прежний, перевод ждёт и прочитан на следующей голове;
//! - то же у монеты, прочитанной нулём: после удачного чтения остаток виден. До 637 откат записывал ноль и снимал перевод;
//! - откат у монеты, которую ещё не читали: без перевода остатка нет и сама не перечитывается; с переводом — ждёт и
//!   прочитана на следующей голове.
//!
//! Площадка, узел и записанные остатки — tests/cash_637_common.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/cash_637_common, tests/route_common, arb::venues::bsc_dex::place_cash.

mod cash_637_common;
mod route_common;

use std::collections::HashMap;

use alloy_primitives::{Address, U256, address};

use arb::venues::bsc_dex::place_cash;

use cash_637_common::*;

/// Монеты BSC по порядку адресов (в нём касса и читает): CAKE, USDT, BTCB, WBNB.
const CAKE: Address = address!("0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82");
const BTCB: Address = address!("0x7130d2a12b9bcbfae4f2634d864a1ee1ce3ead9c");
/// Монета, которой нет во вселенной: касса узнаёт о ней только по переводу.
const NEW: Address = address!("0x2170ed0880ac9a755fd29b2688956bd959f933f8");
const WBNB: Address = address!("0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c");

#[tokio::test]
async fn one_batch_or_one_coin_does_not_spoil_the_others() {
    let (zero, full) = recorded();
    let have = U256::from_be_slice(&full);
    let node = Node::default();
    node.set(&full);
    node.bad.lock().unwrap().insert(CAKE);
    node.revert.lock().unwrap().insert(WBNB); // не читанная монета с откатом
    let p = place(&node, &[CAKE, USDT, BTCB, WBNB], 1).await;
    let cash = p.universe().cash;
    let transfer = |t: Address| place_cash::seen("bsc_dex", OWNER, t);

    // Первая пачка падает всегда — остальные прочитаны.
    p.heads.observe(1);
    until("все четыре пачки", || node.asked() == 4).await;
    until("две монеты прочитаны", || cash.held() == HashMap::from([(USDT, have), (BTCB, have)])).await;
    assert_eq!(node.after(0), [[CAKE], [USDT], [BTCB], [WBNB]]);
    p.heads.observe(2);
    until("снова только упавшая", || node.asked() == 5).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.after(4), [[CAKE]], "WBNB: откат у не читанной монеты сам не повторяется");
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    let told = all.iter().filter(|e| e.message.contains("остатки кошельков не прочитаны"));
    assert_eq!(told.map(|e| e.repeats.unwrap_or(1)).sum::<i64>(), 1);
    node.bad.lock().unwrap().clear();
    p.heads.observe(3);
    until("CAKE прочитана", || cash.held().get(&CAKE) == Some(&have)).await;

    // BTCB и USDT: у BTCB остаток, USDT сперва прочитана нулём.
    transfer(USDT);
    node.set(&zero);
    p.heads.observe(4);
    until("USDT — ноль", || !cash.held().contains_key(&USDT)).await;
    let n = node.asked();
    node.revert.lock().unwrap().extend([USDT, BTCB]);
    transfer(USDT);
    transfer(BTCB);
    p.heads.observe(5);
    until("обе откатились", || node.asked() == n + 2).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(cash.held(), HashMap::from([(CAKE, have), (BTCB, have)]), "откат изменил остаток");
    node.revert.lock().unwrap().clear();
    node.set(&full);
    p.heads.observe(6);
    until("USDT видна", || cash.held().get(&USDT) == Some(&have)).await;
    until("обе перечитаны", || node.asked() == n + 4).await;
    assert_eq!(node.after(n + 2), [[USDT], [BTCB]]);
    p.heads.observe(7);
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.asked(), n + 4, "прочитанное без перевода читается снова");

    // Новая монета: первый же вызов после перевода откатился.
    node.revert.lock().unwrap().insert(NEW);
    transfer(NEW);
    p.heads.observe(8);
    until("новая откатилась", || node.asked() == n + 5).await;
    tokio::time::sleep(QUIET).await;
    assert!(!cash.held().contains_key(&NEW));
    node.revert.lock().unwrap().clear();
    p.heads.observe(9);
    until("новая видна", || cash.held().get(&NEW) == Some(&have)).await;
    assert_eq!(node.after(n + 4), [[NEW], [NEW]]);
}
