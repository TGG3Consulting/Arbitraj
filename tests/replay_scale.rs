//! Файл: tests/replay_scale.rs
//! Что проверяет: масштаб прогона cycle_replay (src/replay/{sched,win_job,win_scan,win_walk,ckpt,gov,assemble}.rs):
//! 1) Итоговый файл байт в байт равен файлу ПРЕЖНЕЙ версии (эталон — прежний последовательный алгоритм: эпизод
//!    moments.rs, окно feed_window.rs of_window целиком в памяти, линейный поиск расчёта, один SettingsAt, row::text)
//!    при 1, 4, 16, 90 потоках и мелких частях (тяжёлое окно делится на десятки частей).
//! 2) Маленький --mem-limit (1 байт): прогон замедляется (один поток, есть ожидания) и дорабатывает, файл тот же.
//! 3) Замер: тяжёлое окно, 1 поток против 4 — время в stderr (CI-машина; ускорение — отношение, не обещание).
//!
//! Контрольные точки и --resume — tests/replay_scale_resume.rs.
//! Данные — tests/replay_scale_common (структура бота, записанные кадры BingX).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay.

mod replay_scale_common;

use std::time::Instant;

use replay_scale_common as c;
use replay_scale_common::refrun::{count, fresh, reference};

#[tokio::test]
async fn same_file_any_threads() {
    let p = c::tmp("thr");
    c::build(&p, 9, 400).await;
    let want = reference(&p).await;
    eprintln!("эталон: {}", count(&want));
    assert!(
        want.contains("\"category\":\"exact\""),
        "есть строки «точно»"
    );
    assert!(want.contains("win:wh:"), "есть строки тяжёлого окна");
    for t in [1, 4, 16, 90] {
        let (got, _) = fresh(&p, &format!("n{t}"), |o| {
            o.threads = t;
            o.part_points = 7;
        })
        .await
        .unwrap();
        assert!(got == want, "{t} потоков: файл другой");
    }
    let (got, _) = fresh(&p, "k", |o| o.threads = 3).await.unwrap();
    assert!(got == want, "части по 256: файл другой");
}

#[tokio::test]
async fn tiny_mem_limit_finishes() {
    let p = c::tmp("mem");
    c::build(&p, 4, 300).await;
    let want = reference(&p).await;
    let (got, waits) = fresh(&p, "m", |o| {
        o.threads = 8;
        o.part_points = 5;
        o.mem_limit = Some(1);
    })
    .await
    .unwrap();
    eprintln!("ожиданий ресурсов при лимите 1 байт: {waits}");
    assert!(got == want, "файл другой");
    assert!(waits > 0, "потоки ждали памяти");
}

#[tokio::test]
async fn heavy_window_speedup() {
    let p = c::tmp("spd");
    c::build(&p, 1, 6000).await;
    let mut times = vec![];
    let mut files = vec![];
    for t in [1, 4] {
        let s = Instant::now();
        let (f, _) = fresh(&p, &format!("s{t}"), |o| {
            o.threads = t;
            o.part_points = 64;
        })
        .await
        .unwrap();
        times.push(s.elapsed().as_secs_f64());
        files.push(f);
    }
    eprintln!(
        "ЗАМЕР тяжёлое окно 6000 точек ({}): 1 поток {:.2} с, 4 потока {:.2} с, ускорение ×{:.2}, ядер {}",
        count(&files[0]),
        times[0],
        times[1],
        times[0] / times[1],
        std::thread::available_parallelism().map_or(1, |n| n.get())
    );
    assert!(files[0] == files[1], "файл тот же");
}
