//! Файл: tests/size_quote_memory_642.rs
//! Что делает: решение 642 — память котировок DEX подбора объёма (quote/size_memory/) на записанных пулах
//! (tests/data/routes_2026-10-29, routes_2026-10-30, route_common). Путь точки — как в quote/market_selection.rs: отпечаток,
//! копия пулов, enter, счёт в cpu::run под коробом подбора, settle.
//! - подбор с памятью (check, on) и без неё — побитово те же котировки; у on третий подбор весь из памяти, у check — счёт;
//! - смена каждого входа меняет отпечаток, цена газа и налоги вызова — находку; разрешений и чаевых в запоминаемой
//!   части нет: они считаются после неё (quote/mod.rs finish);
//! - (а) факт пула сменился посреди подбора — цену по прежним фактам из короба следующий подбор не получает;
//! - доля глубины и котировка точки в любом порядке, между ними сменился факт; короб наполнен до опоры — order.rs;
//! - (б) пул сменился между копией и отпечатком или за время счёта — не запомнено;
//! - запрет пула или другой вход сменился и вернулся внутри подбора — его точки не запоминаются;
//! - off и «не задана» — памяти нет. Вход и порядок шагов боевого пути — tests/size_memory_path_642.rs.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::quote::{size_memory, routing, cpu}, arb::gateway::calc_share, tests/route_common.
//! Моков нет: состояния пулов — записи узла; узел не вызывается.

mod route_common;

#[path = "size_quote_memory_642/inputs.rs"]
mod inputs;
#[path = "size_quote_memory_642/order.rs"]
mod order;
#[path = "size_quote_memory_642/scene.rs"]
mod scene;

use arb::core::types::{PoolRef, Side};

use route_common::{CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS, WBNB_USDT_V2};
use scene::{CALM, SIZES, Turn, plain, point, scene, share, warm};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sizing_with_memory_equals_sizing_without() {
    for (router, memory) in [("classic", "on"), ("graph", "on"), ("graph", "check")] {
        let (p, _turn) = scene(router, memory).await;
        let q = p.quoting();
        for side in [Side::Buy, Side::Sell] {
            for round in 0..3 {
                let one = share();
                for qty in SIZES {
                    let (got, hit) = point(&q, side, qty, &one, &CALM).await;
                    assert_eq!(
                        got,
                        plain(&q, side, qty).await,
                        "{router} {memory} {side:?} {qty} подбор {round}"
                    );
                    assert!(memory == "on" || !hit, "check из памяти не отвечает");
                    assert!(
                        round < 2 || memory == "check" || hit || got.starts_with("ошибка"),
                        "{router} {side:?} {qty}: третий подбор — из памяти"
                    );
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fact_changed_inside_sizing_never_reaches_the_next_one() {
    let (p, _turn) = scene("classic", "on").await;
    let q = p.quoting();
    warm(&q, Side::Sell, "10").await;
    let one = share();
    point(&q, Side::Sell, "100", &one, &CALM).await;
    // Газ обмена всех пулов монеты к USDT вырос: короб до конца подбора держит прежний допуск.
    for pool in [CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS] {
        p.checks
            .update_pool(&PoolRef::Contract(pool), |f| f.gas_sell = Some(900_000));
    }
    let (inside, hit) = point(&q, Side::Sell, "1000", &one, &CALM).await;
    let fresh = plain(&q, Side::Sell, "1000").await;
    assert!(!hit);
    assert_ne!(
        inside, fresh,
        "короб подбора отвечает по прежним фактам — иначе тест ничего не проверяет"
    );
    let next = point(&q, Side::Sell, "1000", &share(), &CALM).await;
    assert_eq!(next, (fresh, false), "следующий подбор считает заново");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pool_changed_around_the_stamp_is_not_kept() {
    let (p, _turn) = scene("classic", "on").await;
    let other = route_common::parts_from("tests/data/routes_2026-10-30").await;
    let q = p.quoting();
    let put = |pool| {
        p.registry
            .put(other.registry.get(&PoolRef::Contract(pool)).unwrap())
    };
    let changes: [&dyn Fn(); 2] = [&|| put(CAKE_WBNB_PCS), &|| put(WBNB_USDT_V2)];
    for (change, copied) in changes.into_iter().zip([true, false]) {
        warm(&q, Side::Buy, "10").await;
        let turn = if copied {
            Turn {
                copied: change,
                ..CALM
            }
        } else {
            Turn {
                entered: change,
                ..CALM
            }
        };
        point(&q, Side::Buy, "1000", &share(), &turn).await;
        let next = point(&q, Side::Buy, "1000", &share(), &CALM).await;
        assert_eq!(
            next,
            (plain(&q, Side::Buy, "1000").await, false),
            "до отпечатка: {copied}"
        );
        // Пересчёт глубины внутри этого счёта отпечаток не сменил: точка запомнена с первого раза.
        let again = point(&q, Side::Buy, "1000", &share(), &CALM).await;
        assert_eq!(
            again,
            (next.0, true),
            "первый подбор на новом состоянии запоминается"
        );
    }
}

/// Запрет пула поставлен и снят внутри одного подбора: запрета уже нет, но в коробе остался отказ этого пула.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ban_set_and_lifted_inside_sizing_is_not_kept() {
    let (p, _turn) = scene("classic", "on").await;
    let q = p.quoting();
    warm(&q, Side::Sell, "10").await;
    let pools = [CAKE_USDT_PCS, CAKE_USDT_UNI].map(PoolRef::Contract);
    let one = share();
    let ban = || {
        for r in &pools {
            p.ctx.index.ban(r, "тест");
        }
    };
    let turn = Turn {
        entered: &ban,
        ..CALM
    };
    point(&q, Side::Sell, "100", &one, &turn).await;
    for r in &pools {
        assert!(p.ctx.index.unban(r), "запрет был и снят");
    }
    let (inside, _) = point(&q, Side::Sell, "1000", &one, &CALM).await;
    let fresh = plain(&q, Side::Sell, "1000").await;
    assert_ne!(
        inside, fresh,
        "короб отвечает без запрещённых пулов — иначе тест ничего не проверяет"
    );
    for qty in ["100", "1000"] {
        let next = point(&q, Side::Sell, qty, &share(), &CALM).await;
        assert_eq!(
            next,
            (plain(&q, Side::Sell, qty).await, false),
            "{qty}: следующий подбор считает заново"
        );
    }
}

/// Входы сменились на одной точке и вернулись к прежним: подбор больше ничего не запоминает.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inputs_that_came_back_inside_sizing_are_not_trusted() {
    let (p, _turn) = scene("classic", "on").await;
    let q = p.quoting();
    warm(&q, Side::Sell, "10").await;
    let one = share();
    let mids = p.mids.active(&p.ctx);
    point(&q, Side::Sell, "10", &one, &CALM).await;
    p.mids.set(Vec::new());
    point(&q, Side::Sell, "10", &one, &CALM).await;
    p.mids.set(mids);
    point(&q, Side::Sell, "1000", &one, &CALM).await;
    let next = point(&q, Side::Sell, "1000", &share(), &CALM).await;
    assert!(!next.1, "точка того подбора не запомнена");
}
