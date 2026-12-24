//! Файл: tests/bsc_dex_send_kept_630.rs
//! Что делает: решение 630 — отправка ордера на Base не ждёт чтение БРОШЕННОГО расчёта (node/kept_read.rs, kept_locks.rs).
//! Цена газа OP Stack — самый строгий случай: последнего известного значения отправка не берёт, при занятом замке ждёт.
//! (1) расчёт завис на первом же запросе (сверка сети узла) и брошен; отправка (GasPrice::fees — её зовёт exec/tx_fee.rs)
//!     шлёт свои запросы — столько же, сколько до 630 (сверка, блок и три вызова оракула), — и кончается, пока узел
//!     молчит брошенному чтению;
//! (2) следующий расчёт брошенное чтение не повторяет и не ждёт: берёт последнюю целую пару (цена, тариф);
//! (3) брошенное чтение доходит до конца, но цену более нового блока не затирает.
//! Данные — записи Base (tests/kept_630_common). Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{quote::gas, node::kept_read}, tests/{route_common, kept_630_common}.

mod kept_630_common;
mod route_common;

use std::time::Duration;

use alloy_primitives::U256;

use arb::venues::bsc_dex::node::kept_read;
use arb::venues::bsc_dex::quote::Quoting;

use kept_630_common::base::base_scene;
use kept_630_common::{BASE_FEE, Node, head};

/// Срок, за который отправка обязана кончиться: узел брошенному чтению не отвечает вовсе.
const SOON: Duration = Duration::from_secs(20);

/// Отправка читает цены газа; узел отвечает только на запросы не раньше `from`, чьё описание подходит.
async fn send(q: &Quoting, node: &Node, from: usize, fits: impl Fn(&str) -> bool) {
    let own = q.clone();
    let task = tokio::spawn(async move { own.gas.fees(&own.ctx, &own.heads).await });
    let work = async {
        while !task.is_finished() {
            node.answer_all(from, &fits);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let in_time = tokio::time::timeout(SOON, work).await;
    assert!(in_time.is_ok(), "отправка ждёт чтение брошенного расчёта: {:?}", node.asked());
    let (_, base) = task.await.unwrap().expect("цены газа отправки");
    assert_eq!(base, BASE_FEE.parse::<U256>().unwrap());
}

/// Известная цена — блока `n`.
fn known(q: &Quoting) -> Option<u64> {
    q.gas.known().map(|(n, _)| n)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn base_send_does_not_wait_for_abandoned_read() {
    let (q, node) = base_scene().await;
    // Расчёт (как Quoting::priced) завис на сверке сети и брошен.
    let calc = q.clone();
    let task = tokio::spawn(kept_read::scope(async move { calc.gas.for_quote(&calc.ctx, &calc.heads).await.map(drop) }));
    assert_eq!(node.nth(0).await, "eth_chainId");
    task.abort();
    assert!(task.await.is_err_and(|e| e.is_cancelled()));

    // (1) Отправка — своими запросами.
    send(&q, &node, 1, |_| true).await;
    let mut own = node.asked().split_off(1);
    own.sort();
    assert_eq!(own, ["block 0x64", "eth_chainId", "oracle 0x64", "oracle 0x64", "oracle 0x64"], "запросы отправки");
    assert_eq!(known(&q), Some(100));

    // (2) Новый блок, брошенное чтение ещё висит: расчёт берёт последнюю пару, запросов не шлёт.
    head(&q, 101);
    let next = kept_read::scope(q.gas.for_quote(&q.ctx, &q.heads));
    let fees = tokio::time::timeout(SOON, next).await.expect("расчёт ждёт брошенное чтение").expect("пара");
    assert_eq!(fees.known().map(|(n, _)| n), Some(100));
    assert_eq!(node.asked().len(), 6, "лишний запрос: {:?}", node.asked());

    // (3) Брошенное чтение пошло дальше (блок 100), отправка успела раньше него (блок 101).
    node.answer(0);
    assert!(node.nth(9).await.ends_with("0x64"));
    send(&q, &node, 10, |what| what.ends_with("0x65")).await;
    assert_eq!(known(&q), Some(101));
    node.answer_all(6, |_| true);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(known(&q), Some(101), "старая цена затёрла новую");
}
