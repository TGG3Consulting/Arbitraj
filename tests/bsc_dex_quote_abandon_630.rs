//! Файл: tests/bsc_dex_quote_abandon_630.rs
//! Что делает: решение 630 — места потоков счёта котировки DEX (quote/cpu.rs) при одном месте на всех
//! (cpu.threads_max = 1); вложенный счёт — tests/bsc_dex_quote_nested_630.rs:
//! (1) брошенная котировка, ждущая ответа узла (decimals токена; узел — локальный, принял запрос и молчит), отдаёт
//!     место сразу, а не после ответа узла; запись замера dex.quote_timing остаётся одна, с dropped и abandoned;
//! (2) работа без abandon::cancellable (проходы кругов, отбор вселенной) брошенным ожиданием не прерывается: место
//!     занято до её конца, и она доходит до конца;
//! (3) прерываются только котировка маршрута и точка цикла — сторож текста мест вызова.
//! Окружение — запись маршрута CAKE (tests/data/routes_2026-10-29, route_common). Места — общий статик процесса, поэтому
//! отдельный бинарник и тесты по очереди (TURN). Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::quote::{abandon, cpu, quote_timing, quote_timing_outer},
//! arb::gateway::cpu_budget, tests/route_common.

mod route_common;

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::Notify;

use arb::core::types::{Quote, Side};
use arb::gateway::cpu_budget;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::quote_timing_outer::Outer;
use arb::venues::bsc_dex::quote::{abandon, cpu, quote_timing};

/// Срок, за который место обязано освободиться (узел молчит много дольше).
const SOON: Duration = Duration::from_secs(5);
/// Срок сети в настройках: заведомо дольше теста.
const NODE_MS: u64 = 600_000;

/// Тесты файла — по одному.
static TURN: Mutex<()> = Mutex::new(());

/// Ведёт тест на своём рантайме и закрывает его без ожидания потоков счёта: вечное ожидание — упавший тест, а не
/// повисший прогон. Ошибок нет (паника — тест).
fn alone(work: impl Future<Output = ()> + Send + 'static) {
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let done = rt.block_on(async { tokio::time::timeout(Duration::from_secs(60), tokio::spawn(work)).await });
    rt.shutdown_background();
    done.expect("тест не уложился в минуту").expect("тест упал");
}

/// Окружение записи с одним местом счёта на весь бот.
async fn parts() -> Parts {
    let p = route_common::parts().await;
    p.ctx.settings.set("cpu.threads_max", Scope::Global, Some(json!(1)), "тест").await.unwrap();
    p
}

/// Ждёт (не дольше SOON), пока занятых мест станет `n`. Возвращает: дождались ли.
async fn until_used(n: usize) -> bool {
    let wait = async {
        while cpu_budget::used() != n {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(SOON, wait).await.is_ok()
}

/// Узел, который принимает запрос и не отвечает. Возвращает: звонок «запрос пришёл».
async fn silent_node(p: &Parts) -> Arc<Notify> {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let asked = Arc::new(Notify::new());
    let bell = asked.clone();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 16 * 1024];
            let _ = s.read(&mut buf).await;
            open.push(s);
            bell.notify_one();
        }
    });
    for (k, v) in [
        ("bsc.node_http_url", json!(url)),
        ("bsc.node_http_rps", json!(100)),
        ("http.timeout_ms", json!(NODE_MS)),
        ("http.body_idle_ms", json!(NODE_MS)),
        ("http.total_ms", json!(NODE_MS)),
        ("http.max_body_bytes", json!(1_000_000)),
        ("log.quote_timing", json!(true)),
        ("log.quote_timing_min_ms", json!(0)),
    ] {
        p.ctx.settings.set(k, Scope::Global, Some(v), "тест").await.unwrap();
    }
    asked
}

/// Записи замера котировки в журнале.
async fn timings(p: &Parts) -> Vec<Value> {
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    all.into_iter().filter(|e| e.kind == "dex.quote_timing").filter_map(|e| e.data).collect()
}

#[test]
fn abandoned_quote_waiting_for_node_frees_its_place() {
    alone(async {
        let p = parts().await;
        let asked = silent_node(&p).await;
        let q = p.quoting();
        let call = tokio::spawn(async move {
            // Как quote/market_selection.rs: прерываемая работа — внутри замера.
            let mut tm = Outer::begin(&q.ctx, "CAKE", Side::Buy, Decimal::ONE);
            let ctx = q.ctx.clone();
            let node = Box::pin(async move {
                q.tokens.decimals(&q.ctx, Address::repeat_byte(0x77)).await?;
                Err::<Quote, _>(q.ctx.err(ErrorCode::NoRoute, "узел ответил"))
            });
            let (_lost, work) = abandon::cancellable(ctx.clone(), node);
            let work = quote_timing::timed(tm.run(), work);
            let _ = cpu::run(&ctx, Box::pin(work)).await;
        });
        tokio::time::timeout(SOON, asked.notified()).await.expect("запрос к узлу не ушёл");
        assert_eq!(cpu_budget::used(), 1, "счёт ждёт узел на своём месте");
        call.abort();
        assert!(until_used(0).await, "брошенная котировка держит место, пока узел молчит");
        let mut got = timings(&p).await;
        for _ in 0..200 {
            if !got.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
            got = timings(&p).await;
        }
        assert_eq!(got.len(), 1, "запись замера брошенной котировки");
        assert_eq!((&got[0]["dropped"], &got[0]["abandoned"]), (&json!(true), &json!(true)), "{}", got[0]);
    });
}

#[test]
fn pass_goes_on_after_its_caller_left() {
    alone(async {
        let p = parts().await;
        let (open, done) = (Arc::new(Notify::new()), Arc::new(AtomicBool::new(false)));
        let (gate, end, ctx) = (open.clone(), done.clone(), p.ctx.clone());
        let call = tokio::spawn(async move {
            let pass = Box::pin(async move {
                gate.notified().await;
                end.store(true, Ordering::Release);
                Ok::<(), GatewayError>(())
            });
            let _ = cpu::run(&ctx, pass).await;
        });
        assert!(until_used(1).await, "проход не начался");
        call.abort();
        assert!(call.await.is_err_and(|e| e.is_cancelled()));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(cpu_budget::used(), 1, "проход прерван");
        open.notify_one();
        assert!(until_used(0).await, "проход не дошёл до конца");
        assert!(done.load(Ordering::Acquire));
    });
}

#[test]
fn only_route_and_cycle_point_are_cancellable() {
    let n = |s: &str| s.matches("abandon::cancellable(").count();
    assert_eq!(n(include_str!("../src/venues/bsc_dex/quote/market_selection.rs")), 1);
    let venue = include_str!("../src/venues/bsc_dex/venue.rs");
    let point = venue.split("async fn dex_cycle_quote(").nth(1).and_then(|x| x.split("async fn ").next());
    assert_eq!((n(venue), point.map(n)), (1, Some(1)), "в venue.rs прерывается только точка цикла");
    for (f, s) in [
        ("venue_scan.rs", include_str!("../src/venues/bsc_dex/venue_scan.rs")),
        ("pools/universe_select.rs", include_str!("../src/venues/bsc_dex/pools/universe_select.rs")),
        ("quote/cpu.rs", include_str!("../src/venues/bsc_dex/quote/cpu.rs")),
    ] {
        // В шапке cpu.rs имя названо без скобки вызова.
        assert_eq!(n(s), 0, "{f}: проход прерывать нельзя");
    }
}
