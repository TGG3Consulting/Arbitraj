//! Файл: tests/dexdex_service_queue.rs
//! Что делает: решение 570 (этап 2 DEX ↔ DEX, судьи Г1, Г2, Е1–Е3, Ж1, Н13, Н14) — отдельная очередь служб вселенной
//! пулов к узлу (venues/bsc_dex/node/service_pace.rs) и уступка узла рынку:
//! (а) рыночная очередь не видит служб: порядок выдачи мест рынку с потоком служб и без — один и тот же, темп рыночной
//!     очереди служба не задаёт; темп служб — dex_dex.universe_rps, вес места = размер пачки;
//! (б) пока у рынка запрос Trade в pace::run (ждёт место или летит) или запрос Check на узле — служба мест не берёт;
//!     Check, ждущий места (узел не нагружает), службу не держит;
//! (в) счётчик уступки возвращается к 0 на всех путях: ответ, ошибка ожидания места (не задан темп), 429 без правила,
//!     отмена в ожидании места, отмена во время send, паника в send — у Trade и у Check;
//! (г) при потоке Check с окнами (конечный спрос на блок) служба получает места в окнах — не голодает бесконечно;
//! (е) решение 691: рынок держит узел непрерывно — с dex_dex.yield_max_ms служба идёт рядом, без неё ждёт;
//! (д) окружение служб не пишет сырой журнал узла (Н14).
//! Запросы к узлу здесь не уходят: `send` — будущее теста (настоящая очередь, настоящий pace::run, настоящая SQLite
//! настроек), как в tests/bsc_dex_node_priority.rs; время — настоящее, шаги — параметры теста, не настройки системы.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{ctx, ctx_service, node::{pace, service_pace, rpc_rec}}, arb::gateway::urgency.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::{Notify, broadcast};

use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::urgency::{self, Urgency};
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::ctx_service::ServiceQueue;
use arb::venues::bsc_dex::node::{pace, rpc_rec, service_pace};

/// Рыночное окружение площадки bsc_dex на своей SQLite: темп рынка `rps`, темп служб `urps` (None — не задан).
async fn market(tag: &str, rps: Option<i64>, urps: Option<i64>) -> Ctx {
    let d = std::env::temp_dir().join(format!("arb-dexdex-sq-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let c = Ctx {
        raw: RawLog::start(d.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: arb::venues::bsc_dex::ctx::Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    };
    let v = Scope::Venue("bsc_dex".into());
    let mut list = vec![("raw.node_rpc", json!(true))];
    if let Some(r) = rps {
        list.push(("bsc.node_http_rps", json!(r)));
    }
    if let Some(r) = urps {
        list.push(("dex_dex.universe_rps", json!(r)));
    }
    for (name, val) in list {
        c.settings.set(name, v.clone(), Some(val), "тест").await.unwrap();
    }
    c
}

/// Окружение служб — как service_ctx (pools/parts_universe.rs): своя очередь, свой резервный узел, тот же счётчик.
fn service_of(m: &Ctx) -> Ctx {
    Ctx {
        pace: Default::default(),
        failover: Default::default(),
        service: Some(ServiceQueue::default()),
        ..m.clone()
    }
}

/// Привратник служб площадки (одна задача на службу).
fn gate(s: &Ctx, m: &Ctx) -> tokio::task::JoinHandle<()> {
    let gate = s.service.as_ref().unwrap().gate.clone();
    tokio::spawn(service_pace::gatekeeper(s.clone(), m.pace.clone(), m.urgent.clone(), gate))
}

/// Запрос с классом `class`, ответ которого ждёт `release` (запрос «на узле», пока не отпустили).
fn held(c: &Ctx, class: Urgency, release: &Arc<Notify>) -> tokio::task::JoinHandle<GatewayResult<()>> {
    let (c, n) = (c.clone(), release.clone());
    tokio::spawn(urgency::scope(class, async move {
        pace::run(&c, 1, || {
            let n = n.clone();
            async move {
                n.notified().await;
                Ok(())
            }
        })
        .await
    }))
}

/// Мгновенный запрос с классом `class` и весом `w`.
fn quick(c: &Ctx, class: Urgency, w: usize) -> tokio::task::JoinHandle<GatewayResult<()>> {
    let c = c.clone();
    tokio::spawn(urgency::scope(class, async move { pace::run(&c, w, || async { Ok(()) }).await }))
}

/// Ответ узла, который не приходит: паника в send.
fn boom() -> GatewayResult<()> {
    panic!("тест: паника в send")
}

/// Ждёт, пока счётчик уступки не станет `n` (не дольше 1 с).
async fn urgent_is(m: &Ctx, n: usize) {
    for _ in 0..200 {
        if m.urgent.load(Ordering::Acquire) == n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("счётчик уступки {} вместо {n}", m.urgent.load(Ordering::Acquire));
}

#[tokio::test]
async fn service_waits_while_trade_in_flight() {
    let m = market("trade-fly", Some(1000), Some(1000)).await;
    let s = service_of(&m);
    let g = gate(&s, &m);
    let rel = Arc::new(Notify::new());
    let trade = held(&m, Urgency::Trade, &rel);
    urgent_is(&m, 1).await;
    let svc = quick(&s, Urgency::Background, 10);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!svc.is_finished(), "служба взяла место при летящем Trade");
    rel.notify_one();
    trade.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(1), svc).await.expect("служба не дождалась уступки").unwrap().unwrap();
    urgent_is(&m, 0).await;
    g.abort();
}

#[tokio::test]
async fn trade_waiting_for_place_holds_service_check_waiting_does_not() {
    // Темп рынка 2 вызова/с: место — 500 мс; первое занимает фон.
    let m = market("trade-wait", Some(2), Some(1000)).await;
    let s = service_of(&m);
    let g = gate(&s, &m);
    quick(&m, Urgency::Background, 1).await.unwrap().unwrap();
    // Check ждёт места — узел не нагружает, служба идёт.
    let check = quick(&m, Urgency::Check, 1);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(m.urgent.load(Ordering::Acquire), 0, "ждущий место Check держит уступку");
    let svc = quick(&s, Urgency::Background, 1);
    tokio::time::timeout(Duration::from_millis(200), svc).await.expect("Check в ожидании места держит службу").unwrap().unwrap();
    check.await.unwrap().unwrap();
    // Trade ждёт места (Ж1) — уступка уже с входа в run.
    let trade = quick(&m, Urgency::Trade, 1);
    urgent_is(&m, 1).await;
    let svc = quick(&s, Urgency::Background, 1);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!trade.is_finished() && !svc.is_finished(), "служба обогнала ждущий Trade");
    trade.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(1), svc).await.unwrap().unwrap().unwrap();
    urgent_is(&m, 0).await;
    g.abort();
}

#[tokio::test]
async fn check_counts_only_in_flight() {
    let m = market("check-fly", Some(1000), Some(1000)).await;
    let s = service_of(&m);
    let g = gate(&s, &m);
    let rel = Arc::new(Notify::new());
    let check = held(&m, Urgency::Check, &rel);
    urgent_is(&m, 1).await;
    let svc = quick(&s, Urgency::Background, 1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!svc.is_finished(), "служба взяла место при Check на узле");
    rel.notify_one();
    check.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(1), svc).await.unwrap().unwrap().unwrap();
    g.abort();
}

/// Решение 691: у рынка всегда есть запрос на узле — с пределом служба уходит рядом с ним, без предела ждёт.
#[tokio::test]
async fn service_is_not_starved_by_endless_checks() {
    let m = market("yield-max", Some(1000), Some(1000)).await;
    m.settings.set(service_pace::YIELD_MAX, Scope::Venue("bsc_dex".into()), Some(json!(20)), "тест").await.unwrap();
    let s = service_of(&m);
    let g = gate(&s, &m);
    let rel = Arc::new(Notify::new());
    let check = held(&m, Urgency::Check, &rel);
    urgent_is(&m, 1).await;
    let t0 = std::time::Instant::now();
    for _ in 0..5 {
        tokio::time::timeout(Duration::from_secs(1), quick(&s, Urgency::Background, 1)).await.expect("служба стоит").unwrap().unwrap();
    }
    assert!(t0.elapsed() >= Duration::from_millis(95), "предел ожидания не выдержан: {:?}", t0.elapsed());
    assert!(!check.is_finished());
    m.settings.set(service_pace::YIELD_MAX, Scope::Venue("bsc_dex".into()), None, "тест").await.unwrap();
    let svc = quick(&s, Urgency::Background, 1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!svc.is_finished(), "без настройки служба ждёт, как раньше");
    rel.notify_one();
    check.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(1), svc).await.unwrap().unwrap().unwrap();
    g.abort();
}

#[tokio::test]
async fn guard_returns_to_zero_on_all_paths() {
    for class in [Urgency::Trade, Urgency::Check] {
        // Отмена во время send.
        let m = market("guard-send", Some(1000), Some(1000)).await;
        let t = held(&m, class, &Arc::new(Notify::new()));
        urgent_is(&m, 1).await;
        t.abort();
        let _ = t.await;
        urgent_is(&m, 0).await;
        // Паника в send.
        let c = m.clone();
        let t = tokio::spawn(urgency::scope(class, async move {
            pace::run(&c, 1, || async { boom() }).await
        }));
        assert!(t.await.is_err());
        urgent_is(&m, 0).await;
        // 429 без правила шлюза — ошибка вызывающему.
        let c = m.clone();
        let r = urgency::scope(class, async move {
            pace::run(&c, 1, || async {
                Err::<(), _>(GatewayError::new(ErrorCode::RateLimited, None, "тест: 429"))
            })
            .await
        })
        .await;
        assert_eq!(r.unwrap_err().code, ErrorCode::RateLimited);
        urgent_is(&m, 0).await;
    }
    // Ошибка ожидания места (темп рынка не задан) — Trade держал счётчик с входа, отпустил при выходе.
    let m = market("guard-wait-err", None, Some(1000)).await;
    let r = urgency::scope(Urgency::Trade, pace::run(&m, 1, || async { Ok(()) })).await;
    assert_eq!(r.unwrap_err().code, ErrorCode::NotConfigured);
    urgent_is(&m, 0).await;
    // Отмена Trade в ожидании места.
    let m = market("guard-wait-abort", Some(1), Some(1000)).await;
    quick(&m, Urgency::Background, 1).await.unwrap().unwrap();
    let t = quick(&m, Urgency::Trade, 1);
    urgent_is(&m, 1).await;
    t.abort();
    let _ = t.await;
    urgent_is(&m, 0).await;
}

/// Порядок выдачи мест рынку: занятая очередь, ждущие приходят в обратном порядке срочности.
async fn market_order(m: &Ctx) -> Vec<Urgency> {
    quick(m, Urgency::Background, 1).await.unwrap().unwrap();
    let done = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = vec![];
    for class in [Urgency::Verify, Urgency::Background, Urgency::Quote, Urgency::Check, Urgency::Trade] {
        let (c, d) = (m.clone(), done.clone());
        tasks.push(tokio::spawn(urgency::scope(class, async move {
            pace::run(&c, 1, || async { Ok(()) }).await.unwrap();
            d.lock().unwrap().push(class);
        })));
        tokio::task::yield_now().await;
    }
    for t in tasks {
        t.await.unwrap();
    }
    let out = done.lock().unwrap().clone();
    drop(done);
    out
}

#[tokio::test]
async fn market_queue_same_with_and_without_service() {
    let m = market("order-alone", Some(20), Some(1000)).await;
    let alone = market_order(&m).await;
    let m2 = market("order-flood", Some(20), Some(1000)).await;
    let s = service_of(&m2);
    let g = gate(&s, &m2);
    // Поток служб всё время, пока рынок выдаёт места.
    let flood = {
        let s = s.clone();
        tokio::spawn(async move {
            loop {
                pace::run(&s, 50, || async { Ok(()) }).await.unwrap();
            }
        })
    };
    let with = market_order(&m2).await;
    flood.abort();
    g.abort();
    assert_eq!(alone, with, "служба изменила порядок выдачи рыночных мест");
    assert_eq!(alone, vec![Urgency::Trade, Urgency::Check, Urgency::Quote, Urgency::Background, Urgency::Verify]);
    // Темп рыночной очереди задаёт только рынок (bsc.node_http_rps), очередь служб — dex_dex.universe_rps.
    assert_eq!(m2.pace.rate(), 20.0);
    assert_eq!(s.pace.rate(), 1000.0);
}

#[tokio::test]
async fn service_rate_and_weight() {
    let m = market("rate", Some(1000), Some(100)).await;
    let s = service_of(&m);
    let t0 = std::time::Instant::now();
    for _ in 0..3 {
        pace::run(&s, 10, || async { Ok(()) }).await.unwrap();
    }
    // Вес 10 при 100 вызовах/с — место 100 мс: третье не раньше 200 мс.
    assert!(t0.elapsed() >= Duration::from_millis(190), "вес пачки не учтён: {:?}", t0.elapsed());
    assert_eq!(m.pace.rate(), 0.0, "рыночная очередь получила места служб");
    // Темп служб не задан — запрос служб не уходит (служба не стартует с причиной, pools/universe.rs).
    let m = market("rate-none", Some(1000), None).await;
    let s = service_of(&m);
    let r = pace::run(&s, 1, || async { Ok(()) }).await;
    assert_eq!(r.unwrap_err().code, ErrorCode::NotConfigured);
}

#[tokio::test]
async fn service_gets_places_in_check_gaps() {
    let m = market("gaps", Some(1000), Some(1000)).await;
    let s = service_of(&m);
    let g = gate(&s, &m);
    let got = Arc::new(Mutex::new(Vec::new()));
    let svc = {
        let (s, got) = (s.clone(), got.clone());
        tokio::spawn(async move {
            loop {
                pace::run(&s, 1, || async { Ok(()) }).await.unwrap();
                got.lock().unwrap().push(std::time::Instant::now());
            }
        })
    };
    // Десять «блоков» по 100 мс: Check на узле 60 мс, затем окно 40 мс.
    let mut gaps = 0;
    for _ in 0..10 {
        let rel = Arc::new(Notify::new());
        let c = held(&m, Urgency::Check, &rel);
        urgent_is(&m, 1).await;
        // Запрос служб, прошедший уступку до прихода Check, — «остаток окна» (Ж1): даём ему закончиться.
        tokio::time::sleep(Duration::from_millis(5)).await;
        got.lock().unwrap().clear();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(got.lock().unwrap().is_empty(), "служба взяла место при Check на узле");
        rel.notify_one();
        c.await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        gaps += usize::from(!got.lock().unwrap().is_empty());
    }
    svc.abort();
    g.abort();
    assert!(gaps >= 8, "служба получила места лишь в {gaps} окнах из 10");
}

#[tokio::test]
async fn service_does_not_write_raw_node_log() {
    let m = market("raw", Some(1000), Some(1000)).await;
    let s = service_of(&m);
    assert!(rpc_rec::on(&m));
    assert!(!rpc_rec::on(&s));
}
