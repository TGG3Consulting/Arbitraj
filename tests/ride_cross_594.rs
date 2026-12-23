//! Файл: tests/ride_cross_594.rs
//! Что делает: решение 594 — чужие идущие продажи в расчёте новой сделки (core/ride_cross.rs) на настоящем ядре, SQLite
//! и адаптере DEX с записанными пулами CAKE 29.10: шаги сделки, сдвиг цены через контракт quote_after, частичная
//! покупка на краю карты тиков. Хвост проданного — ride_cross_tail_594.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, tests/cross_common, arb::core.

mod cross_common;
mod route_common;

use arb::core::deal::Step;
use arb::core::partial::{Choice, choose_quoted};
use arb::core::size::Fail;
use arb::core::{coin_ride, ride_cross, ride_quote};
use arb::gateway::contract::LocalSellRules;
use rust_decimal::Decimal;

use cross_common::live::{boarded, dir, start, step};
use cross_common::{cake_quote, d, edge, same};
use route_common::{
    BTCB, BTCB_WBNB_PCS, CAKE, CAKE_BTCB_UNI, CAKE_USDT_UNI, CAKE_WBNB_PCS, WBNB_USDT_V2,
};

/// Правила продажи на бирже покупки — в этих тестах не зовутся.
type Rules = fn() -> LocalSellRules;

/// T-C5: в счёт — только Transfer и Selling; застрявшая и отданная человеку цену никому не держат (правило 05.12).
#[tokio::test]
async fn only_deals_on_the_way_are_ahead() {
    let (core, p) = start("steps").await;
    let cake = dir("CAKE", CAKE, "mexc", "bsc_dex");
    assert!(ride_cross::none(&core, &cake) && ride_quote::idle(&core, &cake));
    let mut x = boarded(&core, &p, "D1", "3", &[BTCB_WBNB_PCS, WBNB_USDT_V2]).await;
    for (s, ahead) in [
        (Step::Transfer, true),
        (Step::Stuck, false),
        (Step::WaitingHuman, false),
        (Step::Selling, true),
        (Step::Halted, false),
    ] {
        step(&core, &mut x, s).await;
        assert_eq!(!ride_cross::none(&core, &cake), ahead, "{s:?}");
        assert_eq!(
            ride_cross::pending(&core, &cake).len(),
            usize::from(ahead),
            "{s:?}"
        );
        // Докупка выключена и своих сделок нет: впереди своих монет — 0, общего возврата группы нет.
        assert_eq!(ride_quote::sell_ahead(&core, &cake).unwrap(), Decimal::ZERO);
        assert_eq!(coin_ride::group_running(&core, &cake), None);
    }
    step(&core, &mut x, Step::Selling).await;
    let a = ride_cross::pending(&core, &cake);
    assert_eq!((a[0].deal.as_str(), a[0].qty), ("D1", d("3")));
    // Маршрут плана разобран один раз: следующая точка подбора берёт тот же; план сменился — разбор заново.
    let again = ride_cross::pending(&core, &cake);
    assert!(std::sync::Arc::ptr_eq(&a[0].route, &again[0].route));
    x.plan["sell_quote"]["route"]["note"] = serde_json::json!("сменился");
    step(&core, &mut x, Step::Selling).await;
    let fresh = ride_cross::pending(&core, &cake);
    assert!(!std::sync::Arc::ptr_eq(&a[0].route, &fresh[0].route));
    // Продажа на бирже и своя монета — не в счёт.
    assert!(ride_cross::none(
        &core,
        &dir("CAKE", CAKE, "bsc_dex", "mexc")
    ));
    assert!(ride_cross::none(
        &core,
        &dir("BTCB", BTCB, "mexc", "bsc_dex")
    ));
}

/// Сдвиг цены через контракт адаптера; нет общих пулов — та же котировка.
#[tokio::test]
async fn price_is_moved_only_through_a_common_pool() {
    let (core, p) = start("price").await;
    let cake = dir("CAKE", CAKE, "mexc", "bsc_dex");
    boarded(&core, &p, "D1", "3", &[BTCB_WBNB_PCS, WBNB_USDT_V2]).await;
    let q = cake_quote(&p, d("1500"), d("2.5"), &[CAKE_WBNB_PCS, WBNB_USDT_V2]);
    let r = ride_cross::apply(&core, &cake, q.clone()).await.unwrap();
    assert!(r.avg_price < q.avg_price && r.avg_price > Decimal::ZERO);
    let far = cake_quote(&p, d("800"), d("2.5"), &[CAKE_USDT_UNI]);
    let r = ride_cross::apply(&core, &cake, far.clone()).await.unwrap();
    assert!(same(&r, &far));
}

/// Р5: край карты тиков после чужой сделки — обычному расчёту меньший объём, «довезти» частичной покупки не закрыто.
#[tokio::test]
async fn partial_purchase_is_not_refused_by_the_shift() {
    let (core, p) = start("held").await;
    let cake = dir("CAKE", CAKE, "mexc", "bsc_dex");
    boarded(&core, &p, "D1", "1000", &[CAKE_BTCB_UNI, CAKE_USDT_UNI]).await;
    let q = cake_quote(&p, edge(&p, CAKE_USDT_UNI), d("2.5"), &[CAKE_USDT_UNI]);
    let e = ride_cross::apply(&core, &cake, q.clone())
        .await
        .unwrap_err();
    assert!(matches!(e, Fail::TooLarge(_)), "{e:?}");
    let (r, cut) = ride_cross::held(ride_cross::apply(&core, &cake, q.clone())).await;
    let r = r.unwrap();
    assert!(same(&r, &q));
    assert!(cut.is_some_and(|w| w.contains("D1")));
    let back: Result<(Decimal, Rules), String> = Err("пары нет".into());
    let value = r.avg_price * r.fillable_qty;
    assert_eq!(choose_quoted(Ok(value), back), Choice::Deliver(value));
}
