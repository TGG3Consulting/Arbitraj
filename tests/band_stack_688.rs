//! Файл: tests/band_stack_688.rs
//! Что делает: проверка механизма — глубина стека решения 688 на рабочем потоке tokio 2 МиБ (стек по умолчанию; у бота — 4 МиБ,
//! src/runtime.rs), по образцу tests/withdraw_closed_stack_685.rs:
//! - venue-… — настоящие адаптеры: обычный ответ (…-one) и отказ с новым ордером (…-again); у Poloniex обёртка — внутри деления 686;
//! - core-… — «Продать сейчас» на живом ядре (стенд DEOD): core-bare — площадка без обёртки, core-one — с ней, core-again — с отказом
//!   и новым ордером.
//!
//! Переполнение роняет процесс, поэтому сценарий — в дочернем процессе; наименьший достаточный стек печатается в вывод прогона.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common,band_desk_688,deod_661_common}.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod band_desk_688;
mod cex_public_common;
mod deod_661_common;

use std::io::Write;
use std::process::Command;

use arb::core::sell::{BUTTON, market};
use arb::core::types::Side;
use band_688_common::{ask, case, env, orders, refusal, venue};
use band_desk_688::desk;
use deod_661_common::shop::Reply;
use deod_661_common::{Q, deal, frame, stand};

/// Стек рабочего потока tokio по умолчанию, КиБ. Параметр теста.
const WORKER: usize = 2048;
/// Стеки для замера, КиБ, по возрастанию.
const SIZES: [usize; 9] = [256, 512, 768, 1024, 1280, 1536, 1792, 2048, 4096];
const VAR: &str = "ARB_688_STACK";
const PATHS: [&str; 9] = [
    "venue-htx-one", "venue-htx-again", "venue-binance-one", "venue-binance-again", "venue-poloniex-one", "venue-poloniex-again",
    "core-bare", "core-one", "core-again",
];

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
            let again = path.ends_with("again");
            if let Some(v) = ["htx", "binance", "poloniex"].into_iter().find(|v| path.contains(*v)) {
                let e = env(&format!("stack-{path}-{kib}"), v, None, Some(3)).await;
                let other = (400, serde_json::json!({"code": 1, "status": "error", "err-code": "x", "err-msg": "x", "message": "x"}));
                e.srv.on(case(v).place, Some(if again { refusal(v) } else { other }));
                let x = venue(&e, v);
                tokio::spawn(async move { x.trade(ask(v, Side::Sell)).await }).await.unwrap().unwrap_err();
                let want = if again && v != "poloniex" { 2 } else { 1 };
                assert_eq!(orders(&e, v).len(), want);
                return;
            }
            let mut s = stand(&format!("688-stack-{path}-{kib}"), frame(66)).await;
            if path != "core-bare" {
                s = desk(s, false).await;
            }
            if again {
                s.replies(&[Reply::Refuse("price")]);
            }
            let core = s.core.clone();
            tokio::spawn(async move { market(&core, deal("688-STACK", Q, "960"), BUTTON).await }).await.unwrap();
            assert!(!s.saved("688-STACK").sells.is_empty(), "{:#?}", s.lines("688-STACK"));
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

/// Наименьший достаточный стек пути, КиБ.
fn least(path: &str) -> usize {
    SIZES[SIZES.partition_point(|k| !fits(path, *k).0).min(SIZES.len() - 1)]
}

#[test]
fn the_wrapper_fits_the_worker_stack() {
    let mut found: Vec<(&str, usize)> = vec![];
    for three in PATHS.chunks(3) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = three.iter().map(|p| (*p, s.spawn(move || least(p)))).collect();
            found.extend(jobs.into_iter().map(|(p, j)| (p, j.join().unwrap())));
        });
    }
    let table = format!("688 стек, КиБ: {found:?}\n");
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let _ = std::io::stderr().write_all(table.as_bytes());
    for (path, kib) in &found {
        assert!(*kib <= WORKER, "путь {path}: нужно {kib} КиБ, предел {WORKER}\n{table}\n{}", fits(path, WORKER).1);
    }
}
