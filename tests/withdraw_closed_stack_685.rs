//! Файл: tests/withdraw_closed_stack_685.rs
//! Что делает: проверка механизма, не запись — сторож стека решения 685 (по образцу tests/return_again_stack_681.rs) на рабочем потоке
//! tokio с заданным стеком: wait — вывод закрыт заранее, ожидание, перегон, продажа на цели; refused — отказ со сроком, повторный выбор,
//! ожидание; retry — ещё и сорвавшаяся продажа во время ожидания. Входы: stuck::handle прямо (restart_resolve.rs), он же в цикле
//! продолжений (…-hop) и rechoose, как его зовёт executor.rs (leg). Все обязаны поместиться в 2 МиБ; у бота поток 4 МиБ (runtime.rs).
//! Кадры самого executor.rs под leg в замер не входят. Переполнение роняет процесс, поэтому сценарий — в дочернем процессе; наименьший
//! достаточный стек каждого пути печатается в вывод прогона.
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck, relay, withdraw_closed), tests/withdraw_closed_common.
mod deod_661_common;
mod exec_range_common;
mod withdraw_closed_common;

use std::io::Write;
use std::process::Command;

use arb::core::deal::Step;
use arb::core::op_error::OpError;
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
const SIZES: [usize; 9] = [512, 768, 1024, 1280, 1536, 1792, 2048, 3072, 4096];
const VAR: &str = "ARB_685_STACK";
const PATHS: [&str; 7] = ["wait", "wait-hop", "refused", "refused-hop", "retry", "retry-hop", "leg"];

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
            let kind = path.trim_end_matches("-hop").to_string();
            if kind == "refused" {
                c.lock.plan(&[Out::Limit(Some(SHUT))]);
            } else {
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
            x.step = Step::Stuck;
            arb::core::ledger::save(&c.r.s.core, &x).await;
            let core = c.r.s.core.clone();
            let task = async move {
                let why = StuckReason::Unprofitable;
                if kind == "leg" {
                    let e = GatewayError::new(ErrorCode::RateLimited, Some(v("bingx")), "составлено по контракту: слишком часто");
                    hop(rechoose(&core, x, &v("poloniex"), &OpError::from(&e), true)).await
                } else if path.ends_with("-hop") {
                    hop(Box::pin(async move { handle(&core, x, why).await })).await
                } else {
                    handle(&core, x, why).await
                }
            };
            tokio::spawn(task).await.unwrap();
            let t = c.r.s.lines(REST);
            assert_eq!((c.deal().step, c.moved().len()), (Step::Closed, 1), "{t:#?}");
            assert_eq!(count(&t, WAITS), if value.starts_with("retry") { 2 } else { 1 }, "{t:#?}");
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
    let found: Vec<(&str, usize)> = PATHS.iter().map(|p| (*p, least(p))).collect();
    let table = format!("685 стек, КиБ: {found:?}\n");
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let _ = std::io::stderr().write_all(table.as_bytes());
    for path in PATHS {
        let (ok, text) = fits(path, WORKER);
        assert!(ok, "путь {path}: стека {WORKER} КиБ мало\n{table}\n{text}");
    }
}
