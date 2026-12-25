//! Файл: tests/ride_pair_places_680.rs
//! Что проверяет: решение 680 — места счёта у пары котировок (core/ride_pair.rs together): пара брошена или total отказал при
//! идущем ahead — места свободны; одно место на всех — настоящая пара (ride_quote::sell_after на записанных пулах CAKE)
//! доходит до конца; кандидаты заняли всё своё — задача сделки место получает.
//! Кроме теста «одно место», это ПРОВЕРКА МЕХАНИЗМА: вместо маршрута — счёт, ждущий молчащий узел (как
//! tests/bsc_dex_quote_abandon_630.rs). Места — общий статик процесса: отдельный бинарник, тесты по очереди (TURN).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{ride_680_common, route_common}, arb::core::{ride_pair, ride_quote}, arb::gateway::cpu_budget,
//! arb::venues::bsc_dex::quote::{abandon, cpu}.

mod ride_680_common;
mod route_common;

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::Address;

use arb::core::ride_pair::together;
use arb::core::ride_quote::sell_after;
use arb::gateway::cpu_budget::{self, Limits, Tier};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::{abandon, cpu};

use ride_680_common::{Places, Stand, as_point, d, stand};

/// Срок, за который место обязано освободиться или достаться.
const SOON: Duration = Duration::from_secs(5);

/// Тесты файла — по одному.
static TURN: Mutex<()> = Mutex::new(());

/// Ведёт тест на своём рантайме и закрывает его без ожидания потоков счёта: повисший счёт — упавший тест, а не прогон.
fn alone(work: impl Future<Output = ()> + Send + 'static) {
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let done = rt.block_on(async { tokio::time::timeout(Duration::from_secs(120), tokio::spawn(work)).await });
    rt.shutdown_background();
    done.expect("тест не уложился в две минуты").expect("тест упал");
}

/// Ждёт (не дольше SOON), пока условие станет верным. Возвращает: дождались ли.
async fn until(ok: impl Fn() -> bool) -> bool {
    let wait = async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(SOON, wait).await.is_ok()
}

fn limits((total, deal, calc): Places) -> Limits {
    let n = |x: u64| usize::try_from(x).unwrap();
    Limits { total: n(total), reserve_deal: n(deal), reserve_calc: n(calc) }
}

type Work = Pin<Box<dyn Future<Output = Result<(), GatewayError>> + Send>>;

/// Счёт, который держит место и ждёт молчащий узел (прерывается, как котировка маршрута — решение 630).
fn silent(p: &Parts) -> Work {
    let p = p.clone();
    Box::pin(async move {
        let q = p.quoting();
        let node = Box::pin(async move { q.tokens.decimals(&q.ctx, Address::repeat_byte(0x77)).await.map(|_| ()) });
        let (_lost, work) = abandon::cancellable(p.ctx.clone(), node);
        cpu::run(&p.ctx, Box::pin(work)).await
    })
}

/// Стенд с закрытым узлом.
async fn shut(name: &str, at: Places) -> Stand {
    let st = stand(name, "graph", at).await;
    st.node.open(false);
    st
}

#[test]
fn dropped_pair_and_refused_total_give_places_back() {
    alone(async {
        let st = shut("drop", (8, 2, 2)).await;
        let job = tokio::spawn(as_point(together(silent(&st.p), silent(&st.p))));
        assert!(until(|| cpu_budget::used() == 2).await, "пара держит два места");
        job.abort();
        assert!(until(|| cpu_budget::used() == 0).await, "брошенная пара держит место");

        let refuse = Arc::new(tokio::sync::Notify::new());
        let (bell, ctx) = (refuse.clone(), st.p.ctx.clone());
        let total: Work = Box::pin(async move {
            bell.notified().await;
            Err(ctx.err(ErrorCode::NoRoute, "total"))
        });
        let job = tokio::spawn(as_point(together(total, silent(&st.p))));
        assert!(until(|| cpu_budget::used() == 1).await, "ahead держит место");
        refuse.notify_one();
        let out = tokio::time::timeout(SOON, job).await.expect("отказ total ждёт ahead").unwrap();
        assert_eq!(out.unwrap_err().message, "total");
        assert!(until(|| cpu_budget::used() == 0).await, "ahead после отказа total держит место");
    });
}

#[test]
fn one_place_is_enough_for_the_pair() {
    alone(async {
        let st = stand("one", "graph", (1, 0, 0)).await;
        let work = as_point(sell_after(&st.core, &st.dir, d("1000"), d("309.05")));
        let out = tokio::time::timeout(Duration::from_secs(60), work).await.expect("пара ждёт сама себя");
        assert!(out.is_ok(), "{out:?}");
        assert!(until(|| cpu_budget::used() == 0).await);
    });
}

#[test]
fn deal_gets_its_place_when_candidates_took_theirs() {
    alone(async {
        let at = (4, 1, 0);
        let st = shut("deal", at).await;
        let jobs: Vec<_> = (0..2).map(|_| tokio::spawn(as_point(together(silent(&st.p), silent(&st.p))))).collect();
        let full = || cpu_budget::snapshot().used == 3 && cpu_budget::snapshot().waiting == [0, 1, 0];
        assert!(until(full).await, "две пары: три места и один ждущий, {:?}", cpu_budget::snapshot());
        let deal = tokio::time::timeout(SOON, cpu_budget::acquire(limits(at), Tier::Deal)).await;
        drop(deal.expect("задача сделки не получила своё место"));
        jobs.iter().for_each(|j| j.abort());
        assert!(until(|| cpu_budget::used() == 0).await, "места не отданы");
    });
}
