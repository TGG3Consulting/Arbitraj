//! Файл: tests/core_exec_range_stack.rs
//! Что делает: проверка механизма, составлено по документации — сторож стека решения 683 (по образцу
//! tests/return_again_stack_681.rs): первая продажа снята диапазоном → все повторы → сравнение площадок, на рабочем потоке tokio с
//! заданным стеком; стенд собирается на своём большом потоке. Пути: away — перегон и продажа на цели; back — ещё и обратный
//! перегон; fail — срыв до вывода, повторный выбор 681, продажа здесь; plain — без пометки, прежний путь для сравнения.
//! Вход в цикле продолжений (…-hop) — все пути обязаны поместиться в 2 МиБ: само сравнение всегда идёт продолжением цикла. Замер
//! 26.12.2026, отладочная сборка (прогон 51933671562): 1792 КиБ у всех четырёх; 01.01.2027 (решение 770, прогон 53163691454) — 2048.
//! Прямой вход (sell_or_stuck, как у executor.rs) кладёт под цикл кадры первой продажи: 2304 КиБ у всех четырёх, в 2 МиБ не помещается
//! и прежний путь. От него требуется не глубже прежнего. Проверка «2 МиБ в сборке с оптимизацией» в CI не исполняется: tests.yml
//! гоняет отладочную. У бота рабочий поток — 4 МиБ (src/runtime.rs). Переполнение роняет процесс, поэтому сценарий — в дочернем
//! процессе; наименьший достаточный стек каждого пути печатается в вывод прогона.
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
const SIZES: [usize; 12] = [512, 768, 1024, 1280, 1536, 1792, 2048, 2304, 2560, 2816, 3072, 4096];
const VAR: &str = "ARB_683_STACK";
const PATHS: [&str; 4] = ["plain", "away", "back", "fail"];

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
            let sent = match path.trim_end_matches("-hop") {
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

/// Наименьший достаточный стек пути, КиБ (делением пополам: хватило — хватит и большего).
fn least(path: &str) -> usize {
    SIZES[SIZES.partition_point(|k| !fits(path, *k).0).min(SIZES.len() - 1)]
}

#[test]
fn the_comparison_fits_the_worker_stack() {
    let found: Vec<(&str, usize, usize)> = PATHS.iter().map(|p| (*p, least(p), least(&format!("{p}-hop")))).collect();
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let table = format!("683 стек, КиБ (путь, прямой вход, вход в цикле): {found:?}\n");
    let _ = std::io::stderr().write_all(table.as_bytes());
    let old = found[0].1;
    for (path, direct, _) in &found {
        let (ok, text) = fits(&format!("{path}-hop"), WORKER);
        assert!(ok, "путь {path}-hop: стека {WORKER} КиБ мало\n{table}\n{text}");
        assert!(*direct <= old, "прямой вход {path} глубже прежнего пути\n{table}");
        assert!(cfg!(debug_assertions) || *direct <= WORKER, "прямой вход {path}: стека {WORKER} КиБ мало\n{table}");
    }
}
