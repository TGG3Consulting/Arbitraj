//! Файл: tests/replay_alloc_bench.rs
//! Что делает: папка данных для замера распределителя памяти cycle_replay (.github/workflows/replay-alloc-bench.yml,
//! 14.12.2026): структура бота из tests/replay_scale_common (эпизоды биржа ↔ биржа, тяжёлое окно с кадрами BingX и
//! точками DEX). Размер — переменные окружения: BENCH_DATA (папка, обязательна), BENCH_POINTS (точек тяжёлого окна,
//! по умолчанию 30000), BENCH_EPS (эпизодов, по умолчанию 200). Сам замер — запуск программы cycle_replay разных
//! сборок на этой папке (скрипт .github/replay-alloc-bench.sh), здесь только данные.
//! Тест помечен #[ignore]: в обычном прогоне тестов не идёт.
//! Кто вызывает: cargo test --test replay_alloc_bench -- --ignored (только workflow замера).
//! От чего зависит: tests/replay_scale_common.

mod replay_scale_common;

use std::path::PathBuf;

/// Число из переменной окружения или значение по умолчанию.
fn env_num(name: &str, def: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(def)
}

#[tokio::test]
#[ignore = "вручную: готовит данные замера в BENCH_DATA (replay-alloc-bench.yml)"]
async fn make_bench_data() {
    let p = PathBuf::from(std::env::var("BENCH_DATA").expect("BENCH_DATA — папка данных замера"));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(p.join("episodes")).unwrap();
    std::fs::create_dir_all(p.join("windows")).unwrap();
    let (pts, eps) = (env_num("BENCH_POINTS", 30000), env_num("BENCH_EPS", 200));
    replay_scale_common::build(&p, eps, pts).await;
    eprintln!(
        "BENCH_DATA готова: {}, точек тяжёлого окна {pts}, эпизодов {eps}",
        p.display()
    );
}
