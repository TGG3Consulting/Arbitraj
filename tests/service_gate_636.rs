//! Файл: tests/service_gate_636.rs
//! Что делает: решение 636 — пробуждение ждущих уступки узла одно на вселенную площадки (parts_universe.rs service_ctx).
//! Окружений служб у площадки несколько (служба вселенной, сеанс слушателей, касса), привратник — один, у службы:
//! - рынок держит узел (Trade; Check), запросы ждут из трёх разных service_ctx, рынок отпустил узел — ушли все;
//! - запрос с пробуждением, которого привратник не знает (service_of — так service_ctx был устроен до 636), в той же
//!   сцене остаётся ждать: счётчик уже 0, но разбудить его некому. На прежнем коде так вели себя сеанс и касса, поэтому
//!   первая проверка на нём падает;
//! - пробуждение одно у всех service_ctx площадки (и у привязанных к счёту) и разное у разных площадок; темп, резервный
//!   узел и счёт ожидания у каждого окружения свои.
//!
//! Узел не нужен: `send` — будущее теста; очередь, привратник, счётчик и SQLite настроек — настоящие.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{ctx, parts, parts_universe, node}.

mod route_common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use arb::gateway::errors::GatewayResult;
use arb::gateway::urgency::{self, Urgency};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::node::{pace, service_pace};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::parts_universe::service_of;

/// Площадка с темпом рынка и служб. Ошибок нет (паника теста).
async fn place() -> Parts {
    let p = Parts::new(route_common::ctx().await);
    for (name, v) in [("bsc.node_http_rps", 1000), ("dex_dex.universe_rps", 500)] {
        let at = Scope::Venue("bsc_dex".into());
        p.ctx.settings.set(name, at, Some(json!(v)), "тест").await.unwrap();
    }
    p
}

/// Пробуждение окружения служб.
fn gate(c: &Ctx) -> Arc<Notify> {
    c.service.as_ref().expect("окружение служб").gate.clone()
}

/// Запрос класса `class`: ответ приходит по `release`, а без него — сразу.
fn ask(c: &Ctx, class: Urgency, release: Option<Arc<Notify>>) -> JoinHandle<GatewayResult<()>> {
    let c = c.clone();
    tokio::spawn(urgency::scope(class, async move {
        pace::run(&c, 1, || {
            let r = release.clone();
            async move {
                if let Some(r) = r {
                    r.notified().await;
                }
                Ok(())
            }
        })
        .await
    }))
}

/// Ждёт, пока `ok` не станет верным (до 5 с). Ошибок нет (паника теста).
async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}");
}

/// Сцена: рынок держит узел запросом класса `class`, службы ждут, рынок отпускает.
async fn all_go(class: Urgency) {
    let p = place().await;
    // Как в pools/universe.rs run: привратник — на пробуждении окружения службы.
    let service = p.service_ctx();
    let urgent = p.ctx.urgent.clone();
    let keeper = tokio::spawn(service_pace::gatekeeper(service.clone(), p.ctx.pace.clone(), urgent.clone(), gate(&service)));
    let release = Arc::new(Notify::new());
    let market = ask(&p.ctx, class, Some(release.clone()));
    until("запрос рынка на узле", || urgent.load(Ordering::Acquire) == 1).await;
    // Служба, сеанс слушателей (universe_pools.rs build), касса (place_cash.rs step) — каждый зовёт service_ctx сам.
    let envs = [service, p.service_ctx(), p.service_ctx()];
    let waiting: Vec<_> = envs.iter().map(|c| ask(c, Urgency::Background, None)).collect();
    let alone = service_of(&p.ctx);
    let stuck = ask(&alone, Urgency::Background, None);
    until("места в очередях служб выданы", || envs.iter().chain([&alone]).all(|c| c.pace.rate() == 500.0)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(waiting.iter().all(|t| !t.is_finished()), "{class:?}: служба не уступила узел рынку");
    release.notify_one();
    market.await.unwrap().unwrap();
    assert_eq!(urgent.load(Ordering::Acquire), 0);
    for (i, t) in waiting.into_iter().enumerate() {
        let got = tokio::time::timeout(Duration::from_secs(5), t).await;
        got.unwrap_or_else(|_| panic!("{class:?}: окружение служб {i} не проснулось")).unwrap().unwrap();
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!stuck.is_finished(), "{class:?}: чужое пробуждение кто-то будит — сцена ничего не доказывает");
    stuck.abort();
    keeper.abort();
}

#[tokio::test]
async fn trade_released_wakes_every_service_env() {
    all_go(Urgency::Trade).await;
}

#[tokio::test]
async fn check_released_wakes_every_service_env() {
    all_go(Urgency::Check).await;
}

#[tokio::test]
async fn one_gate_per_place_other_parts_are_own() {
    let p = place().await;
    let (a, b, bound) = (p.service_ctx(), p.service_ctx(), p.bound("w1").service_ctx());
    assert!(Arc::ptr_eq(&gate(&a), &gate(&b)) && Arc::ptr_eq(&gate(&a), &gate(&bound)), "пробуждений у площадки несколько");
    let other = Parts::new(p.ctx.for_place("eth_dex")).service_ctx();
    assert!(!Arc::ptr_eq(&gate(&a), &gate(&other)), "пробуждение общее у двух площадок");
    // Общее — только пробуждение: темп и счёт ожидания у каждой очереди свои.
    pace::run(&a, 1, || async { Ok(()) }).await.unwrap();
    assert_eq!((a.pace.rate(), b.pace.rate()), (500.0, 0.0));
    let waited = |c: &Ctx| c.service.as_ref().unwrap().waited_us.clone();
    assert!(!Arc::ptr_eq(&waited(&a), &waited(&b)));
}
