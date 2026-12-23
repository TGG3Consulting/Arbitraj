//! Файл: tests/v4native_584_once.rs
//! Что проверяет: слияние решений 584 и 579 — фоновый прогрев нативного пути (exec/native_warm.rs run) один на площадку:
//! - запуск адаптера (BscDex::watch_settings, как main.rs) — один проход; вход Площадки в режим П, смена канала ядра
//!   (перезапуск задач П) и выход новых проходов не дают; изменение настройки после них — ровно один проход;
//! - в коде прогрев запускается в одном месте — bsc_dex/mod.rs.
//!
//! Узел не отвечает: сверка не проходит, и каждый проход каждого прогрева снова читает код роутера — чтения считают
//! прогревы (сверенное не перечитывается, второй прогрев был бы не виден).
//! От чего зависит: venues/bsc_dex/{mod, place_tasks}.rs, exec/native_warm.rs, v4native_node, route_common.

mod route_common;
mod v4native_node;

use std::path::Path;
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use arb::gateway::contract::Venue;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::resubscribe::place::{Note, text};
use v4native_node::{Node, PERMIT2, ROUTER, set, setup};

/// Сколько раз прочитан код роутера с прошлого вызова: ждёт первого чтения (`some`), затем — пока чтения не стихнут.
async fn reads(n: &Node, some: bool) -> usize {
    let want = format!("eth_getCode {ROUTER}");
    let mut sum = 0;
    let mut quiet = 0;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let k = n.taken().iter().filter(|s| **s == want).count();
        sum += k;
        quiet = if k > 0 { 0 } else { quiet + 1 };
        if quiet >= 20 && (sum > 0 || !some) {
            break;
        }
    }
    sum
}

#[tokio::test]
async fn warm_runs_once_per_venue_in_place_mode() {
    let (p, _, n) = setup("x-584-once", "uniswap_v4", PERMIT2).await;
    let bsc = || Scope::Venue("bsc_dex".into());
    set(&p, "dex.chain", bsc(), json!("bsc")).await;
    set(&p, "venue.enabled", bsc(), json!(true)).await;
    n.down(true);
    n.taken();
    let dex = BscDex::new(p.ctx.clone());
    dex.watch_settings(p.ctx.settings.subscribe());
    let one = reads(&n, true).await;
    assert!(one > 0, "запуск адаптера — проход прогрева");
    // П: вход, повтор тем же каналом, другой канал (перезапуск задач П), выход.
    let (tx, _rx) = mpsc::channel(4096);
    let (tx2, _rx2) = mpsc::channel(4096);
    for out in [tx.clone(), tx, tx2] {
        dex.attach_place(out, true).await.unwrap();
    }
    let log = p.ctx.journal.list(1000, None).await.unwrap();
    assert!(
        log.iter().any(|e| e.message == text(Note::StartedNoCex)),
        "Площадка в режиме П"
    );
    assert_eq!(
        reads(&n, false).await,
        0,
        "режим П своего прогрева не запускает"
    );
    set(&p, "smart.max_splits", bsc(), json!(4)).await;
    assert_eq!(
        reads(&n, true).await,
        one,
        "изменение настройки в П — один прогрев, один проход"
    );
    dex.detach_place().await.unwrap();
    set(&p, "smart.max_splits", bsc(), json!(5)).await;
    assert_eq!(
        reads(&n, true).await,
        one,
        "после выхода из П — тот же один прогрев"
    );
}

/// Файлы .rs каталога, где есть `what` в строке кода (не комментарий).
fn files(dir: &Path, what: &str, out: &mut Vec<String>) {
    for f in std::fs::read_dir(dir).unwrap() {
        let f = f.unwrap().path();
        if f.is_dir() {
            files(&f, what, out);
        } else if f.extension().is_some_and(|x| x == "rs") {
            let s = std::fs::read_to_string(&f).unwrap();
            let k = s
                .lines()
                .filter(|l| !l.trim_start().starts_with("//") && l.contains(what))
                .count();
            out.extend((0..k).map(|_| f.display().to_string()));
        }
    }
}

#[test]
fn warm_is_spawned_only_by_watch_settings() {
    let mut out = Vec::new();
    files(Path::new("src"), "native_warm::run(", &mut out);
    assert_eq!(out, ["src/venues/bsc_dex/mod.rs"]);
}
