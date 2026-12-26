//! Файл: tests/core_exec_range_stack.rs
//! Что делает: проверка механизма, составлено по документации — сторож стека решения 683 (по образцу
//! tests/return_again_stack_681.rs): первая продажа снята диапазоном → все повторы → сравнение площадок. Всё — на рабочем потоке
//! tokio со стеком 2 МиБ, как у бота; стенд собирается на своём большом потоке. Пути: away — перегон и продажа на цели; back — ещё
//! и обратный перегон; fail — срыв до вывода, повторный выбор 681, продажа здесь; plain — без пометки, прежний путь для сравнения.
//! Вход — вне цикла продолжений и внутри него (hop). Переполнение роняет процесс, поэтому сценарий — в дочернем процессе;
//! наименьший достаточный стек каждого пути печатается в вывод прогона.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, sell_loop, relay), tests/exec_range_common.
mod deod_661_common;
mod exec_range_common;

use std::io::Write;
use std::process::Command;

use arb::core::sell::sell_or_stuck;
use arb::core::sell_loop::hop;
use deod_661_common::*;
use exec_range_common::way::Cut;
use exec_range_common::*;

/// Стек рабочего потока tokio по умолчанию, КиБ (runtime::Builder::thread_stack_size). Параметр теста.
const WORKER: usize = 2048;
/// Стеки для замера, КиБ, по возрастанию.
const SIZES: [usize; 9] = [512, 768, 1024, 1280, 1536, 1792, 2048, 3072, 4096];
const VAR: &str = "ARB_683_STACK";
const PATHS: [&str; 5] = ["plain", "away", "away-hop", "back", "fail"];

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
            let r = range(&format!("stack-{path}-{kib}"), BETTER, "poloniex", 2).await;
            let sent = match path.as_str() {
                "plain" => {
                    r.way.cuts.lock().unwrap().insert("bingx", Cut::Plain);
                    0
                }
                "back" => {
                    *r.way.after.lock().unwrap() = Some((r.s.polo.clone(), level("0.0040", "1000000")));
                    2
                }
                "fail" => {
                    *r.way.no_address.lock().unwrap() = 9;
                    0
                }
                _ => 1,
            };
            let x = gain();
            arb::core::ledger::save(&r.s.core, &x).await;
            let core = r.s.core.clone();
            let task = async move {
                if path.ends_with("hop") {
                    hop(Box::pin(async move { sell_or_stuck(&core, x).await })).await
                } else {
                    sell_or_stuck(&core, x).await
                }
            };
            tokio::spawn(task).await.unwrap();
            let t = r.s.lines(REST);
            assert_eq!(r.sent().len(), sent, "{t:#?}");
            assert_eq!(count(&t, COMPARED), usize::from(!value.starts_with("plain")), "{t:#?}");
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

#[test]
fn the_comparison_fits_the_worker_stack() {
    let mut table = String::new();
    for path in PATHS {
        let least = SIZES.iter().find(|k| fits(path, **k).0);
        table.push_str(&format!("683 стек, путь {path}: хватает {least:?} КиБ\n"));
    }
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let _ = std::io::stderr().write_all(table.as_bytes());
    for path in PATHS {
        let (ok, text) = fits(path, WORKER);
        assert!(ok, "путь {path}: стека {WORKER} КиБ мало\n{table}\n{text}");
    }
}
