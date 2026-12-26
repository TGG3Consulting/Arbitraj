//! Файл: tests/return_depth_stack_682.rs
//! Что делает: сторож стека решения 682 (по образцу tests/return_again_stack_681.rs) — самый длинный путь «Перегона»: появился
//! сосед → пересчёт (цель — парой котировок после соседа) → срыв до запроса вывода → повторный выбор 681 → второй срыв. Всё на
//! рабочем потоке tokio со стеком 2 МиБ, как у бота. Стенд собирается на своём большом потоке; площадка-цель — pool.rs.
//! Два входа: прямой stuck::handle (restart_resolve.rs) и продолжение цикла sell_loop::hop. Переполнение роняет процесс, поэтому
//! сценарий — в дочернем процессе; наименьший достаточный стек каждого входа печатается в вывод прогона (plain — без соседа).
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck, relay, return_depth, return_again), tests/deod_661_common.
mod deod_661_common;
mod return_depth_682_common;

use std::io::Write;
use std::process::Command;

use arb::core::sell_loop::hop;
use arb::core::stuck::handle;
use arb::core::stuck_reason::StuckReason;
use deod_661_common::*;
use return_depth_682_common::pool::install;
use return_depth_682_common::{put, rider};
use rust_decimal::Decimal;

/// Стек рабочего потока tokio по умолчанию, КиБ (runtime::Builder::thread_stack_size). Параметр теста.
const WORKER: usize = 2048;
/// Стеки для замера, КиБ, по возрастанию.
const SIZES: [usize; 9] = [512, 768, 1024, 1280, 1536, 1792, 2048, 3072, 4096];
const VAR: &str = "ARB_682_STACK";

/// Дочерний сценарий: «вход:КиБ» из переменной; без неё — ничего.
#[test]
fn child() {
    let Ok(v) = std::env::var(VAR) else { return };
    let (way, kib) = v.split_once(':').unwrap();
    let (way, kib) = (way.to_string(), kib.parse::<usize>().unwrap());
    let run = move || {
        let mut b = tokio::runtime::Builder::new_multi_thread();
        let rt = b.worker_threads(2).thread_stack_size(kib * 1024).enable_all().build().unwrap();
        rt.block_on(async move {
            let s = both(&format!("682-stack-{way}-{kib}"), "0.000126", "0.0084").await;
            let p = install(&s, Decimal::ZERO, Decimal::ZERO, true).await;
            let news = !way.starts_with("plain");
            if news {
                let core = s.core.clone();
                p.hooks.lock().unwrap().push_back(Box::new(move || put(&core, rider("682-N", "poloniex", "bsc_dex", "100"))));
            }
            let x = tail();
            arb::core::ledger::save(&s.core, &x).await;
            let (core, why) = (s.core.clone(), StuckReason::Partial(d(LEFT)));
            let task = async move {
                if way.ends_with("hop") {
                    hop(Box::pin(async move { handle(&core, x, why).await })).await
                } else {
                    handle(&core, x, why).await
                }
            };
            tokio::spawn(task).await.unwrap();
            let t = s.lines(REST);
            waits(&s, &t);
            let count = |what: &str| t.iter().filter(|l| l.contains(what)).count();
            assert_eq!(count("Один раз выбираем выход заново"), 1, "{t:#?}");
            assert_eq!(count("считаем ещё раз"), usize::from(news), "{t:#?}");
        });
    };
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(run).unwrap().join().unwrap();
}

/// Прошёл ли сценарий на таком стеке; второе — конец вывода, если нет.
fn fits(way: &str, kib: usize) -> (bool, String) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact", "--nocapture", "--test-threads=1"])
        .env(VAR, format!("{way}:{kib}"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).chars().rev().take(1500).collect::<Vec<_>>();
    (out.status.success(), text.into_iter().rev().collect())
}

#[test]
fn recount_and_second_choice_fit_the_worker_stack() {
    let mut table = String::new();
    for way in ["plain-hop", "plain-direct", "hop", "direct"] {
        let least = SIZES.iter().find(|k| fits(way, **k).0);
        table.push_str(&format!("682 стек, вход {way}: хватает {least:?} КиБ\n"));
    }
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let _ = std::io::stderr().write_all(table.as_bytes());
    for way in ["hop", "direct"] {
        let (ok, text) = fits(way, WORKER);
        assert!(ok, "вход {way}: стека {WORKER} КиБ мало\n{table}\n{text}");
    }
}
