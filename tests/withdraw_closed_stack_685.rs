//! Файл: tests/withdraw_closed_stack_685.rs
//! Что делает: проверка механизма, не запись — сторож стека решения 685 (по образцу tests/core_exec_range_stack.rs) на рабочем потоке
//! tokio с заданным стеком: open — вывод открыт, прежний путь для сравнения; wait — закрыт заранее, ожидание, перегон, продажа на цели;
//! refused — отказ со сроком, повторный выбор, ожидание; retry — сорвавшаяся продажа во время ожидания. Входы и требования:
//! - …-hop (продажа продолжением цикла) и leg (rechoose, как его зовёт executor.rs; кадры самого executor.rs в замер не входят) — 2 МиБ;
//! - …-sell (sell_or_stuck прямо, как у executor.rs) — не глубже 2304 КиБ: столько занимал прямой вход до решения 685 (сторож 683,
//!   прогон 51933671562);
//! - wait-handle (stuck::handle прямо) — в 2 МиБ не помещается: ожидание начинается циклом поверх кадров первого «Перегона». Так режим
//!   зовёт только restart_resolve.rs, и монета там лежит на DEX, где вывод не закрывается. Требование — 2560 КиБ: замер и один шаг запаса.
//!
//! Замер 26.12.2026, отладочная сборка (прогон 51946395319), КиБ: hop и leg — 1792, open-sell — 2048, прочие …-sell — 1792, wait-handle —
//! 2304. У бота рабочий поток — 4 МиБ (src/runtime.rs).
//! Переполнение роняет процесс, поэтому сценарий — в дочернем процессе; наименьший достаточный стек каждого пути печатается в вывод прогона.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, stuck, relay, withdraw_closed), tests/withdraw_closed_common.
mod deod_661_common;
mod exec_range_common;
mod withdraw_closed_common;

use std::io::Write;
use std::process::Command;

use arb::core::deal::Step;
use arb::core::op_error::OpError;
use arb::core::sell::sell_or_stuck;
use arb::core::sell_loop::hop;
use arb::core::stuck::handle;
use arb::core::stuck_reason::StuckReason;
use arb::core::withdraw_closed::rechoose;
use arb::gateway::errors::{ErrorCode, GatewayError};
use deod_661_common::shop::Reply;
use deod_661_common::*;
use exec_range_common::*;
use withdraw_closed_common::door::Out;
use withdraw_closed_common::*;

/// Стек рабочего потока tokio по умолчанию, КиБ (runtime::Builder::thread_stack_size). Параметр теста.
const WORKER: usize = 2048;
/// Стеки для замера, КиБ, по возрастанию.
const SIZES: [usize; 11] = [768, 1024, 1280, 1536, 1792, 2048, 2304, 2560, 2816, 3072, 4096];
const VAR: &str = "ARB_685_STACK";
const PATHS: [&str; 10] = [
    "open-hop", "wait-hop", "refused-hop", "retry-hop", "leg", "open-sell", "wait-sell", "refused-sell", "retry-sell", "wait-handle",
];
/// Предел прямого входа stuck::handle, КиБ (шапка).
const HANDLE: usize = 2560;
/// Предел прямого входа sell_or_stuck, КиБ: замер решения 683 до решения 685 (шапка).
const SELL: usize = 2304;

/// Дочерний сценарий: «путь:КиБ» из переменной; без неё — ничего.
#[test]
fn child() {
    let Ok(value) = std::env::var(VAR) else { return };
    let (path, kib) = value.split_once(':').unwrap();
    let (path, kib) = (path.to_string(), kib.parse::<usize>().unwrap());
    let run = move || {
        let mut b = tokio::runtime::Builder::new_multi_thread();
        let rt = b.worker_threads(2).thread_stack_size(kib * 1024).enable_all().build().unwrap();
        rt.block_on(async move {
            let c = case(&format!("stack-{path}-{kib}"), BETTER, 1).await;
            let kind = path.split('-').next().unwrap().to_string();
            if kind == "refused" {
                c.lock.plan(&[Out::Limit(Some(SHUT))]);
            } else if kind != "open" {
                c.lock.shut(SHUT);
            }
            if kind == "retry" {
                let shop = c.r.s.bingx.clone();
                c.once_waiting(move || {
                    shop.0.replies.lock().unwrap().push_back(Reply::Empty);
                    shop.0.after_order.lock().unwrap().push_back(level(HERE, "500000"));
                    *shop.0.bids.lock().unwrap() = level(GOOD, "500000");
                });
            }
            let mut x = if kind == "leg" { first_leg() } else { loss() };
            if !path.ends_with("sell") {
                x.step = Step::Stuck;
            }
            arb::core::ledger::save(&c.r.s.core, &x).await;
            let core = c.r.s.core.clone();
            let task = async move {
                let why = StuckReason::Unprofitable;
                if kind == "leg" {
                    let e = GatewayError::new(ErrorCode::RateLimited, Some(v("bingx")), "составлено по контракту: слишком часто");
                    hop(rechoose(&core, x, &v("poloniex"), &OpError::from(&e), true)).await
                } else if path.ends_with("-hop") {
                    hop(Box::pin(async move { handle(&core, x, why).await })).await
                } else if path.ends_with("-sell") {
                    sell_or_stuck(&core, x).await
                } else {
                    handle(&core, x, why).await
                }
            };
            tokio::spawn(task).await.unwrap();
            let t = c.r.s.lines(REST);
            assert_eq!((c.deal().step, c.moved().len()), (Step::Closed, 1), "{t:#?}");
            let waits = match value.split('-').next().unwrap() {
                "open" => 0,
                "retry" => 2,
                _ => 1,
            };
            assert_eq!(count(&t, WAITS), waits, "{t:#?}");
        });
    };
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(run).unwrap().join().unwrap();
}

/// Прошёл ли сценарий на таком стеке; второе — конец вывода, если нет.
fn fits(path: &str, kib: usize) -> (bool, String) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact", "--nocapture", "--test-threads=1"])
        .env(VAR, format!("{path}:{kib}"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).chars().rev().take(1500).collect::<Vec<_>>();
    (out.status.success(), text.into_iter().rev().collect())
}

/// Наименьший достаточный стек пути, КиБ (делением пополам: хватило — хватит и большего).
fn least(path: &str) -> usize {
    SIZES[SIZES.partition_point(|k| !fits(path, *k).0).min(SIZES.len() - 1)]
}

#[test]
fn the_wait_fits_the_worker_stack() {
    // По три пути сразу: сценарии почти всё время ждут срока.
    let mut found: Vec<(&str, usize)> = vec![];
    for three in PATHS.chunks(3) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = three.iter().map(|p| (*p, s.spawn(move || least(p)))).collect();
            found.extend(jobs.into_iter().map(|(p, j)| (p, j.join().unwrap())));
        });
    }
    let table = format!("685 стек, КиБ: {found:?}\n");
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let _ = std::io::stderr().write_all(table.as_bytes());
    for (path, kib) in &found {
        let max = match path.rsplit('-').next().unwrap() {
            "sell" => SELL,
            "handle" => HANDLE,
            _ => WORKER,
        };
        assert!(*kib <= max, "путь {path}: нужно {kib} КиБ, предел {max}\n{table}\n{}", fits(path, max).1);
    }
}
