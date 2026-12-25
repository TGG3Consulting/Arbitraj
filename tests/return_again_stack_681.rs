//! Файл: tests/return_again_stack_681.rs
//! Что делает: сторож стека решения 681 (по образцу tests/core_close_return_stack_399.rs) — «Перегон» сорвался до запроса
//! вывода, выход выбран заново, второй срыв ушёл прежним путём: всё это на рабочем потоке tokio со стеком 2 МиБ, как у бота.
//! Стенд (tests/deod_661_common) собирается на своём большом потоке: на 2 МиБ идёт только путь сделки, как в работе.
//! Два входа: прямой stuck::handle (так зовёт restart_resolve.rs после перезапуска — цикла продолжений ещё нет) и
//! продолжение цикла sell_loop::hop (обычная продажа).
//! Переполнение роняет процесс, поэтому сценарий идёт в дочернем процессе (тест child), а сторож читает его код выхода.
//! Наименьший достаточный стек каждого входа печатается в вывод прогона — виден запас и цена повторного выбора против
//! одного срыва (once — повтор уже был, прежний путь).
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck, sell_loop, relay, return_again), tests/deod_661_common.
mod deod_661_common;

use std::io::Write;
use std::process::Command;

use arb::core::sell_loop::hop;
use arb::core::stuck::handle;
use arb::core::stuck_reason::StuckReason;
use deod_661_common::*;

/// Стек рабочего потока tokio по умолчанию, КиБ (runtime::Builder::thread_stack_size). Параметр теста.
const WORKER: usize = 2048;
/// Стеки для замера, КиБ, по возрастанию.
const SIZES: [usize; 9] = [512, 768, 1024, 1280, 1536, 1792, 2048, 3072, 4096];
const VAR: &str = "ARB_681_STACK";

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
            let s = both(&format!("681-stack-{way}-{kib}"), "0.000126", "0.0084").await;
            s.settled().await;
            let mut x = tail();
            x.reselected = way == "once";
            arb::core::ledger::save(&s.core, &x).await;
            let (core, why) = (s.core.clone(), StuckReason::Partial(d(LEFT)));
            let task = async move {
                if way == "hop" {
                    hop(Box::pin(async move { handle(&core, x, why).await })).await
                } else {
                    handle(&core, x, why).await
                }
            };
            tokio::spawn(task).await.unwrap();
            let t = s.lines(REST);
            waits(&s, &t);
            let again = t.iter().filter(|l| l.contains("Один раз выбираем выход заново")).count();
            assert_eq!(again, usize::from(!v.starts_with("once")), "{t:#?}");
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
fn second_choice_fits_the_worker_stack() {
    let mut table = String::new();
    for way in ["once", "hop", "direct"] {
        let least = SIZES.iter().find(|k| fits(way, **k).0);
        table.push_str(&format!("681 стек, вход {way}: хватает {least:?} КиБ\n"));
    }
    // Мимо перехвата вывода теста: замер нужен и в зелёном прогоне.
    let _ = std::io::stderr().write_all(table.as_bytes());
    for way in ["hop", "direct"] {
        let (ok, text) = fits(way, WORKER);
        assert!(ok, "вход {way}: стека {WORKER} КиБ мало\n{table}\n{text}");
    }
}
