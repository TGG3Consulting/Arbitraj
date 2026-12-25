//! Файл: tests/ride_pair_latency_680.rs
//! Что делает: решение 680 — замер точки докупки (настоящий ride_quote::sell_after на записанных пулах CAKE 29.10): подряд /
//! подряд ещё раз (собственный разброс) / одновременно, варианты по кругу. Нагрузка — 1, 3 и 8 направлений по 4 точки, рядом
//! одна обычная котировка и одна котировка яруса сделки. Ордеров, ключей с деньгами и сети нет.
//! Обязательно (правка О2 критики): итоги равны, котировок в точке две, места счёта отданы. Время — только справка в логе:
//! машина CI маленькая, пулов в записи шесть; меньше CORES ядер — «не измерено». Настоящий выигрыш — замер после выкладки
//! (docs/TASKS.md, 680).
//! Места и счётчики — общий статик процесса: отдельный бинарник, один тест. Отчёт пишется прямо в stderr: вывод
//! прошедшего теста cargo прячет.
//! Кто вызывает: cargo test (сборка release — точнее).
//! От чего зависит: tests/{ride_680_common, route_common}, arb::core::ride_quote, arb::gateway::cpu_budget.

mod ride_680_common;
mod route_common;

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::costs_quote::fetch;
use arb::core::ride_quote::sell_after;
use arb::core::size::Fail;
use arb::gateway::cpu_budget::{self, Tier};
use arb::gateway::quote_purpose;

use ride_680_common::{Stand, as_point, d, seen, stand};

/// Ядер, начиная с которых время пары о чём-то говорит (total, ahead, рабочие потоки tokio).
const CORES: usize = 4;
/// Кругов замера: сборка без оптимизации — только проверка равенства.
const ROUNDS: usize = if cfg!(debug_assertions) { 5 } else { 60 };
/// Монеты впереди и четыре точки пачки (параметры проверки).
const AHEAD: &str = "5000";
const POINTS: [&str; 4] = ["100", "400", "1500", "6000"];
const VARIANTS: [&str; 3] = ["подряд", "подряд ещё раз", "одновременно"];

fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "680 замер: {line}");
}

/// Медиана и p95, мс.
fn stat(v: &mut [Duration]) -> String {
    v.sort();
    let ms = |i: usize| v[i.min(v.len() - 1)].as_secs_f64() * 1000.0;
    format!("медиана {:.2} мс, p95 {:.2} мс", ms(v.len() / 2), ms(v.len() * 95 / 100))
}

/// Точка: вариант 2 — ярус кандидата (одновременно), остальные — ярус сделки (подряд). Возвращает: время и итог.
async fn point(st: Arc<Stand>, variant: usize, qty: Decimal) -> (Duration, Result<Value, Fail>) {
    let t = Instant::now();
    let work = as_point(sell_after(&st.core, &st.dir, qty, d(AHEAD)));
    let r = if variant == 2 { work.await } else { cpu_budget::scope(Tier::Deal, work).await };
    (t.elapsed(), seen(&r))
}

/// Одна котировка рядом с точками: яруса `tier`. Возвращает: время.
async fn single(st: Arc<Stand>, tier: Tier) -> Duration {
    let t = Instant::now();
    let r = cpu_budget::scope(tier, as_point(fetch(&st.core, &st.dir, true, d("700"), None))).await;
    assert!(r.is_ok(), "{r:?}");
    t.elapsed()
}

fn quotes() -> u64 {
    quote_purpose::snapshot().iter().map(|(_, full, _)| full).sum()
}

/// Замер одной нагрузки: направлений `dirs`, точек `points`; `beside` — рядом обычная котировка и котировка сделки.
async fn load(st: &Arc<Stand>, dirs: usize, points: usize, beside: bool, name: &str) {
    let mut took: [Vec<Duration>; 3] = Default::default();
    let mut deal: [Vec<Duration>; 3] = Default::default();
    let mut want: Option<Vec<Result<Value, Fail>>> = None;
    for round in 0..ROUNDS * 3 {
        // Порядок вариантов сдвигается с каждым кругом: первый в круге не всегда один и тот же.
        let variant = (round + round / 3) % 3;
        let before = quotes();
        let jobs: Vec<_> = (0..dirs * points)
            .map(|i| tokio::spawn(point(st.clone(), variant, d(POINTS[i % points]))))
            .collect();
        let near = beside.then(|| [Tier::Calc, Tier::Deal].map(|t| tokio::spawn(single(st.clone(), t))));
        let mut got = vec![];
        for j in jobs {
            let (t, r) = j.await.unwrap();
            assert!(r.is_ok(), "{name}: {r:?}");
            took[variant].push(t);
            got.push(r);
        }
        let mut extra = 0;
        if let Some([plain, own]) = near {
            plain.await.unwrap();
            deal[variant].push(own.await.unwrap());
            extra = 2;
        }
        assert_eq!(quotes() - before, (dirs * points * 2 + extra) as u64, "{name}: число котировок");
        assert_eq!(want.get_or_insert_with(|| got.clone()), &got, "{name}: {}", VARIANTS[variant]);
    }
    for v in 0..3 {
        let own = if deal[v].is_empty() { String::new() } else { format!("; котировка сделки рядом: {}", stat(&mut deal[v])) };
        say(&format!("{name}, {}: точка — {}{own}", VARIANTS[v], stat(&mut took[v])));
    }
}

/// Обе котировки точки по отдельности.
async fn alone(st: &Arc<Stand>, name: &str) {
    for (what, qty) in [("total", d(AHEAD) + d(POINTS[0])), ("ahead", d(AHEAD))] {
        let mut took = vec![];
        for _ in 0..ROUNDS {
            let t = Instant::now();
            let r = as_point(fetch(&st.core, &st.dir, true, qty, None)).await;
            assert!(r.is_ok(), "{r:?}");
            took.push(t.elapsed());
        }
        say(&format!("{name}, только {what}: {}", stat(&mut took)));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_latency() {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let build = if cfg!(debug_assertions) { "без оптимизации" } else { "release" };
    say(&format!("ядер {cores}, сборка {build}, кругов {ROUNDS}"));
    if cores < CORES {
        say(&format!("выигрыш НЕ ИЗМЕРЕН: ядер меньше {CORES}, числа ниже — справочно"));
    }
    for router in ["classic", "graph"] {
        // Как на боте 25.12: 80 мест, 8 — сделке, 24 — кандидатам.
        let st = Arc::new(stand("latency", router, (80, 8, 24)).await);
        // Прогрев: цена газа и разрешения — в память.
        single(st.clone(), Tier::Calc).await;
        alone(&st, router).await;
        load(&st, 1, 1, false, &format!("{router}, 1 точка")).await;
        for dirs in [1, 3, 8] {
            load(&st, dirs, POINTS.len(), true, &format!("{router}, направлений {dirs} по 4 точки (справочно)")).await;
        }
    }
    let free = async {
        while cpu_budget::used() != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), free).await.expect("места счёта не отданы");
}
