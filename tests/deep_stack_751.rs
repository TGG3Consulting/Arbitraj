//! Файл: tests/deep_stack_751.rs
//! Что делает: сторож стека решения 751 (по образцу tests/return_depth_stack_682.rs) — «Перегон» с запросом самого полного стакана на
//! каждой из трёх котировок, ордером и частью по полному, на рабочем потоке tokio бота (runtime.rs WORKER_STACK). Переполнение роняет
//! процесс, поэтому сценарий — в дочернем процессе; наименьший достаточный стек печатается в вывод прогона (plain — без запроса).
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck), arb::runtime, tests/deod_661_common, tests/wkc_751.
mod deod_661_common;
mod wkc_751;

use std::io::Write;
use std::process::Command;

use arb::core::deal::Step;
use arb::core::stuck_reason::StuckReason;
use deod_661_common::*;
use wkc_751::*;

/// Стеки для замера, КиБ, по возрастанию.
const SIZES: [usize; 8] = [512, 768, 1024, 1280, 1536, 2048, 3072, 4096];
const VAR: &str = "ARB_751_STACK";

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
            let s = wkc(&format!("stack-{way}-{kib}"), if way == "plain" { 0 } else { 20 }, &[1000]).await;
            if way == "part" {
                s.bingx.0.bids.lock().unwrap().truncate(30);
            } else {
                s.bingx.0.after_quote.lock().unwrap().extend([nudged(1), nudged(2)]);
            }
            let x = wkc_deal("751-STACK");
            arb::core::ledger::save(&s.core, &x).await;
            let core = s.core.clone();
            tokio::spawn(async move { arb::core::stuck::handle(&core, x, StuckReason::Unprofitable).await }).await.unwrap();
            let (step, t) = (s.saved("751-STACK").step, s.lines("751-STACK"));
            assert_eq!(step, if way == "part" { Step::WaitingHuman } else { Step::Closed }, "{t:#?}");
            let n = s.bingx.0.deep.asked().len();
            assert_eq!(n, match way.as_str() { "plain" => 0, "part" => 1.max(n), _ => 3 }, "{t:#?}");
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
fn a_sale_by_the_full_book_fits_the_worker_stack() {
    let mut table = String::new();
    for way in ["plain", "full", "part"] {
        let least = SIZES.iter().find(|k| fits(way, **k).0);
        table.push_str(&format!("751 стек, вход {way}: хватает {least:?} КиБ\n"));
    }
    let _ = std::io::stderr().write_all(table.as_bytes());
    for way in ["full", "part"] {
        let (ok, text) = fits(way, arb::runtime::WORKER_STACK / 1024);
        assert!(ok, "вход {way}\n{table}\n{text}");
    }
}
