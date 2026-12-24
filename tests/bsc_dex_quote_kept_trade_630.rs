//! Файл: tests/bsc_dex_quote_kept_trade_630.rs
//! Что делает: решение 630 — котировка сделки не ждёт зависшее чужое чтение (node/kept_read.rs), на настоящей котировке
//! (Quoting::quote) и узле, который отвечает только по звонку теста:
//! (1) класс Trade не ждёт чтение класса Check: чтение Check висит, Trade шлёт своё и идёт дальше;
//! (2) котировка исполнения (gateway/patience.rs exec_scope) и финальная (quote_stage.rs final_scope) не ждут даже
//!     чтение своего класса;
//! (3) запросов у котировки исполнения столько же, сколько чтений: каждое один раз, ожиданий чужого — ни одного;
//! (4) признак исполнения не теряется в потоке счёта (abandon::cancellable → cpu::run): чтение внутри него — своё;
//! (5) книга займа (quote/cycle_loan.rs): зависшее брошенное чтение СТАРОГО блока новому блоку не мешает, того же блока — ждут;
//! (6) обратное, для сравнения: обычный расчёт того же класса чужое чтение ждёт и второго запроса не шлёт.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::quote, arb::gateway::{urgency, patience, quote_stage},
//! tests/{route_common, kept_630_common}.

mod kept_630_common;
mod route_common;

use std::time::Duration;

use rust_decimal::Decimal;
use tokio::task::JoinHandle;

use arb::core::types::Side;
use arb::gateway::urgency::{self, Urgency};
use arb::gateway::{patience, quote_stage};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::kept_read;
use arb::venues::bsc_dex::quote::{Quoting, abandon, cpu, cycle_loan};

use kept_630_common::{Node, cake, scene};
use route_common::{CAKE, USDT};

/// Кто котирует.
#[derive(Clone, Copy, PartialEq)]
enum Who {
    Calc,
    Exec,
    Final,
}

/// Настоящая котировка отдельной задачей.
fn quote(q: &Quoting, class: Urgency, who: Who) -> JoinHandle<()> {
    let q = q.clone();
    tokio::spawn(urgency::scope(class, async move {
        let coin = cake();
        let work = q.quote(&coin, Side::Buy, Decimal::from(5_000));
        let _ = match who {
            Who::Calc => work.await,
            Who::Exec => patience::exec_scope(work).await,
            Who::Final => quote_stage::final_scope(work).await,
        };
    }))
}

/// Котировка класса `first` висит на decimals монеты. Возвращает: окружение, узел и её задачу.
async fn hung(first: Urgency) -> (Quoting, Node, JoinHandle<()>) {
    let (q, node) = scene(None).await;
    let task = quote(&q, first, Who::Calc);
    assert_eq!(node.nth(0).await, format!("decimals {CAKE:#x}"));
    (q, node, task)
}

/// Вторая котировка шлёт своё чтение того же, получает ответ и идёт дальше, пока первое висит.
async fn passes_hung(first: Urgency, who: Who, case: &str) {
    let (q, node, task) = hung(first).await;
    let second = quote(&q, Urgency::Trade, who);
    assert_eq!(node.nth(1).await, format!("decimals {CAKE:#x}"), "{case}: своего запроса нет");
    node.answer(1);
    let next = node.nth(2).await;
    assert_ne!(next, format!("decimals {CAKE:#x}"), "{case}: повтор вместо следующего чтения");
    assert!(!task.is_finished(), "{case}: первое чтение не висело");
    // (3) Дальше отвечаем сразу: у исполнения и финальной каждое чтение — один запрос.
    let mut i = 2;
    while !second.is_finished() {
        if node.asked().len() > i {
            node.answer(i);
            i += 1;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let own: Vec<String> = node.asked().split_off(1);
    let cached = own.iter().filter(|a| a.starts_with("decimals") || *a == "eth_gasPrice").count();
    let mut uniq = own.clone();
    uniq.retain(|a| a.starts_with("decimals") || a == "eth_gasPrice");
    uniq.sort();
    uniq.dedup();
    assert_eq!((cached, uniq.len()), (5, 5), "{case}: чтений не пять по одному: {own:?}");
    assert!(!task.is_finished(), "{case}: первое чтение не висело до конца");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trade_does_not_wait_for_hung_check_read() {
    let run = passes_hung(Urgency::Check, Who::Calc, "Trade против Check");
    tokio::time::timeout(Duration::from_secs(60), run).await.expect("котировка сделки ждёт чужое чтение");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn execution_and_final_do_not_wait_even_for_own_class() {
    for (who, case) in [(Who::Exec, "исполнение"), (Who::Final, "финальная")] {
        let run = passes_hung(Urgency::Trade, who, case);
        tokio::time::timeout(Duration::from_secs(60), run).await.unwrap_or_else(|_| panic!("{case}: ждёт чужое чтение"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn execution_mark_survives_the_calc_thread() {
    let (q, node, task) = hung(Urgency::Trade).await;
    let inner = q.clone();
    let calc = urgency::scope(Urgency::Trade, patience::exec_scope(async move {
        let ctx = inner.ctx.clone();
        let read = Box::pin(async move { inner.tokens.decimals(&inner.ctx, CAKE).await });
        let (_lost, work) = abandon::cancellable(ctx.clone(), read);
        cpu::run(&ctx, Box::pin(work)).await
    }));
    let calc = tokio::spawn(calc);
    assert_eq!(node.nth(1).await, format!("decimals {CAKE:#x}"), "исполнение в потоке счёта ждёт чужое чтение");
    node.answer(1);
    assert_eq!(calc.await.unwrap().expect("decimals"), 18);
    assert!(!task.is_finished(), "первое чтение не висело");
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loan_book_of_old_block_does_not_hold_new_one() {
    let (q, node) = scene(None).await;
    let list = serde_json::json!(["morpho_blue 0x00000000000000000000000000000000000000b1"]);
    q.ctx.settings.set("dex_dex.lenders", Scope::Venue("bsc_dex".into()), Some(list), "тест").await.unwrap();
    let book = |at: u64| {
        let ctx = q.ctx.clone();
        tokio::spawn(kept_read::scope(async move { cycle_loan::book(&ctx, USDT, at).await.map(|rows| rows.len()) }))
    };
    let old = book(100);
    assert_eq!(node.nth(0).await, "batch 0x64");
    old.abort();
    assert!(old.await.is_err_and(|e| e.is_cancelled()));
    // Новый блок: своё чтение сразу, старое ещё висит.
    let new = book(101);
    assert_eq!(node.nth(1).await, "batch 0x65", "план цикла ждёт чтение старого блока");
    // Тот же новый блок второй раз не спрашивается: ждут идущее чтение.
    let same = book(101);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(node.asked().len(), 2, "{:?}", node.asked());
    node.answer(1);
    assert_eq!((new.await.unwrap().unwrap(), same.await.unwrap().unwrap()), (1, 1));
    assert_eq!(node.asked().len(), 2, "{:?}", node.asked());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_calc_shares_read_of_its_class() {
    let (q, node, task) = hung(Urgency::Trade).await;
    let second = quote(&q, Urgency::Trade, Who::Calc);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(node.asked().len(), 1, "второй запрос того же: {:?}", node.asked());
    node.answer(0);
    assert_ne!(node.nth(1).await, format!("decimals {CAKE:#x}"));
    task.abort();
    second.abort();
}
