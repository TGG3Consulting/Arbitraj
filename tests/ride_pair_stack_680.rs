//! Файл: tests/ride_pair_stack_680.rs
//! Что проверяет: решение 680 — сколько стека нужно потоку, который опрашивает точку докупки (настоящий ride_quote::sell_after
//! на записанных пулах CAKE) и подбор объёма целиком: одновременно против «подряд». Рабочий поток tokio у бота — 2 МиБ
//! (thread_stack_size не задан). Пара не должна требовать заметно больше стека, чем прежний порядок (GROWTH).
//! Как меряется: переполнение роняет процесс, поэтому наименьший стек ищется дочерними запусками этого же бинарника
//! (тест child под переменной окружения); стенд строится на обычных потоках, в малом потоке идёт только опрос.
//! Замер 25.12 (GitHub, четыре ядра): точка — 544 КиБ в release и 1 296 / 1 312 КиБ без оптимизации (подряд / одновременно);
//! подбор — 624 и 1 696 КиБ в обоих порядках.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{ride_680_common, route_common, size_common}, arb::core::ride_quote, arb::gateway::cpu_budget.

mod ride_680_common;
mod route_common;
#[path = "ride_680_common/search.rs"]
mod search;
mod size_common;

use std::io::Write;
use std::process::{Command, Stdio};

use arb::core::ride_quote::sell_after;
use arb::gateway::cpu_budget::{self, Tier};

use ride_680_common::{as_point, d, stand};

/// Дочернему запуску: «вид порядок байт».
const CHILD: &str = "ARB_680_STACK";
/// Стек рабочего потока tokio по умолчанию, байт.
const WORKER: usize = 2 * 1024 * 1024;
/// Насколько больше стека вправе требовать пара: 1/16 стека рабочего потока.
const GROWTH: usize = WORKER / 16;
/// Точность поиска, байт.
const STEP: usize = 16 * 1024;
/// Верх поиска, байт.
const TOP: usize = 16 * 1024 * 1024;

/// Работа вида `what` в потоке со стеком `stack`. Ошибок нет: не хватило стека — процесс падает.
async fn work(what: String, deal: bool) {
    let st = stand("stack", "graph", (64, 8, 8)).await;
    let rec = size_common::Rec::load("ride-pair-stack-680").await;
    let rt = tokio::runtime::Handle::current();
    let stack = std::env::var(CHILD).unwrap().rsplit(' ').next().unwrap().parse().unwrap();
    let body = move || {
        let tier = if deal { Tier::Deal } else { Tier::Calc };
        match what.as_str() {
            "точка" => {
                let one = Box::pin(sell_after(&st.core, &st.dir, d("1000"), d("5000")));
                assert!(rt.block_on(cpu_budget::scope(tier, as_point(one))).is_ok());
            }
            // Подбор — из кучи, как core/profit.rs.
            _ => {
                let run = Box::pin(search::run(&st, &rec, d("300"), d("309.05"), 4));
                assert!(rt.block_on(cpu_budget::scope(tier, as_point(run))).is_ok());
            }
        }
    };
    let t = std::thread::Builder::new().stack_size(stack).spawn(body).unwrap();
    tokio::task::spawn_blocking(move || t.join().unwrap()).await.unwrap();
}

/// Дочерний запуск; без переменной окружения ничего не делает.
#[test]
fn child() {
    let Ok(ask) = std::env::var(CHILD) else { return };
    let (what, rest) = ask.split_once('|').unwrap();
    let (what, deal) = (what.to_string(), rest.starts_with("подряд"));
    std::thread::Builder::new()
        .stack_size(TOP)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().thread_stack_size(TOP).enable_all().build().unwrap();
            rt.block_on(work(what, deal));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Хватает ли `stack` байт.
fn fits(what: &str, order: &str, stack: usize) -> bool {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "child", "--test-threads", "1"]).env(CHILD, format!("{what}|{order} {stack}"));
    c.stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success()
}

/// Наименьший стек с точностью STEP.
fn need(what: &str, order: &str) -> usize {
    assert!(fits(what, order, TOP), "{what}, {order}: не проходит и при {TOP} байт — дело не в стеке");
    let (mut lo, mut hi) = (0, TOP / STEP);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if fits(what, order, mid * STEP) { hi = mid } else { lo = mid }
    }
    hi * STEP
}

#[test]
fn pair_needs_no_more_stack_than_the_sequence() {
    if std::env::var(CHILD).is_ok() {
        return;
    }
    for what in ["точка", "подбор"] {
        let old = need(what, "подряд");
        let _ = writeln!(std::io::stderr(), "680 стек: {what}, подряд: {} КиБ", old / 1024);
        assert!(fits(what, "одновременно", old + GROWTH), "{what}: паре мало {} КиБ", (old + GROWTH) / 1024);
    }
}
