//! Файл: tests/dexdex_apart_send_667.rs
//! Что проверяет: решение 667 — отправка кругов DEX ↔ DEX и покупок Ethereum отдельно (сцена решения 627: свой узел и строители на
//! локальных адресах):
//! - строитель включил откат круга — он выключен только для кругов, покупка уходит всем; откат покупки — наоборот; channel.enabled
//!   ставит человек, и оно действует на обе цели;
//! - своя матрица чаевых кругов не меняет матрицу площадки, по которой платят покупки, и наоборот;
//! - своё значение пары «DEX ↔ DEX» у каждой общей настройки видит только круг;
//! - своя доля потоков счёта кругов: подбор не ждёт прохода, второй подбор ждёт с пустыми руками.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::{closed, quote}. Настройки: числа сцены.

mod private_buy_common;

use std::time::Duration;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Side, TradeRequest};
use arb::gateway::cpu_budget::{Limits, Tier, acquire, snapshot};
use arb::settings::schema::Kind;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::settings::{catalog, circle_view};
use arb::venues::bsc_dex::closed::builders::ALL;
use arb::venues::bsc_dex::closed::cycle;
use arb::venues::bsc_dex::closed::path::Purpose::{self, Buy, Cycle};
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::quote::cpu_circle;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{Fate, builders_on, coin, posts_until, set, swap};

/// Сколько строителей готовы для цели.
fn ready(c: &Ctx, p: Purpose) -> usize {
    ALL.iter().filter(|b| b.lane_for(c, p).is_ok()).count()
}

/// Отправляет круг или покупку тем путём, который выберет адаптер, и ждёт итога.
async fn send(env: &Env, nonces: &Nonces, what: Purpose) {
    let ok = if what == Buy {
        swap(env, nonces, Side::Buy).await
    } else {
        let req = TradeRequest {
            venue: env.ctx.venue(), asset: coin(0x77), side: Side::Sell, qty: Decimal::ONE, worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
            deal_id: "круг667".into(), route: None, exit_position: false, remeasure: None,
            cash: arb::core::types::Cash::Base,
            client_id: None,
        };
        let slot = nonces.acquire(&env.ctx).await.unwrap_or_else(|e| panic!("{}", e.message));
        let call = (Address::repeat_byte(0x42), vec![0xc1, 0xc1].into(), U256::ZERO);
        let run = cycle::send(env, &slot, call, None, (None, None), &req);
        tokio::time::timeout(Duration::from_secs(20), run).await.expect("итог круга не пришёл")
    };
    if let Err(e) = ok {
        panic!("{what:?}: {}", e.message);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reverted_circle_and_a_reverted_purchase_switch_builders_off_apart() {
    for (guilty, other) in [(Cycle, Buy), (Buy, Cycle)] {
        let (w, env, nonces) = builders_on(&format!("apart667-{guilty:?}")).await;
        let c = &env.ctx;
        assert_eq!((ready(c, Buy), ready(c, Cycle)), (5, 5));
        *w.fate.lock().unwrap() = Fate::Reverted;
        *w.extra.lock().unwrap() = "Titan (titanbuilder.xyz)".into();
        send(&env, &nonces, guilty).await;
        for _ in 0..500 {
            if ready(c, guilty) < 5 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!((ready(c, guilty), ready(c, other)), (4, 5), "{guilty:?}");
        assert!(ALL[0].lane(c).is_ok(), "channel.enabled меняет только человек");
        // Другая цель уходит всем пяти строителям, как без отката.
        let before = posts_until(&w, 5).await.len();
        send(&env, &nonces, other).await;
        let sent = posts_until(&w, before + 5).await;
        assert!(sent[before..].iter().any(|(id, _)| id == "eth_titan"), "{guilty:?}: {sent:?}");
        set(c, "channel.enabled", Scope::Channel("eth_titan".into()), json!(false)).await;
        assert_eq!((ready(c, Buy), ready(c, Cycle)), (4, 4));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_matrix_is_its_own() {
    let (_w, env, _) = builders_on("apart667-tips").await;
    let (c, eth) = (&env.ctx, "eth_dex");
    let pay = |c: &Ctx| c.settings.venue_tips(eth).map(|m| m.tip_usdt(Decimal::ONE_HUNDRED));
    let ladder = |pct: &str| json!([{"from": "0", "to": null, "pct": pct}]);
    let put = async |scope: Scope, rows: &[(&str, Value)]| {
        for (n, v) in rows {
            set(c, n, scope.clone(), v.clone()).await;
        }
    };
    let (own, venue) = (Scope::VenueDir("dex_dex".into()), Scope::Venue(eth.into()));
    let mine = c.circle();
    let is = |buy: Option<u32>, circle: Option<u32>| {
        assert_eq!((pay(c), pay(&mine)), (buy.map(Decimal::from), circle.map(Decimal::from)));
    };
    is(None, None);
    put(venue, &[("send.tip_matrix_enabled", json!(true)), ("send.tip_matrix", ladder("10"))]).await;
    is(Some(10), Some(10));
    put(own.clone(), &[("send.tip_matrix", ladder("30"))]).await;
    is(Some(10), Some(30));
    put(own, &[("send.tip_matrix_enabled", json!(false))]).await;
    is(Some(10), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn circles_wait_for_their_own_calc_share_with_empty_hands() {
    let (_w, env, _) = builders_on("apart667-cpu").await;
    let circle = env.ctx.circle();
    let lim = Limits { total: 8, reserve_deal: 0, reserve_calc: 0 };
    let enter = |t: Tier| tokio::time::timeout(Duration::from_millis(200), cpu_circle::enter(&circle, lim, t));
    let (own, place) = enter(Tier::Calc).await.expect("не задана — предела нет");
    assert!(own.is_none());
    drop(place);
    set(&env.ctx, "dex_dex.calc_threads_max", Scope::Venue("eth_dex".into()), json!(1)).await;
    // Проход держит фоновую долю — подбор входа его не ждёт.
    let pass = enter(Tier::Background).await.expect("проход");
    let plan = enter(Tier::Calc).await.expect("подбор ждёт прохода");
    assert!(pass.0.is_some() && plan.0.is_some());
    // Второй подбор ждёт своей доли и мест общего предела не занимает.
    let second = tokio::spawn({
        let circle = circle.clone();
        async move { cpu_circle::enter(&circle, lim, Tier::Calc).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((second.is_finished(), snapshot().used, snapshot().waiting), (false, 2, [0, 0, 0]));
    drop(plan);
    let second = tokio::time::timeout(Duration::from_secs(5), second).await.expect("доля свободна").unwrap();
    assert!(second.0.is_some());
    // Общий предел занят другим — подбор ждёт и идёт, когда место освободилось.
    drop((second, pass));
    let full = Limits { total: 1, ..lim };
    let other = acquire(full, Tier::Calc).await;
    let waits = tokio::spawn({
        let circle = circle.clone();
        async move { cpu_circle::enter(&circle, full, Tier::Calc).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waits.is_finished());
    drop(other);
    assert!(tokio::time::timeout(Duration::from_secs(5), waits).await.expect("место свободно").unwrap().0.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_value_is_seen_only_by_circles() {
    let (_w, env, _) = builders_on("apart667-values").await;
    let (st, dex, pair) = (&env.ctx.settings, "eth_dex", || Scope::VenueDir("dex_dex".into()));
    let circle = st.circle();
    let mut seen = 0;
    for def in catalog::all().filter(|d| circle_view::own(d.name)) {
        let read = |s: &Store| s.resolve(def.name, Some(dex), None);
        let was = read(st);
        assert_eq!(read(&circle), was, "{}: пара не задана — как раньше", def.name);
        let mine = match def.kind {
            Kind::Integer => json!(7),
            Kind::Decimal => json!("7"),
            Kind::Choice => json!(def.choices[0]),
            Kind::Bool => json!(true),
            Kind::TipMatrix => json!([{"from": "0", "to": null, "pct": "3"}]),
            _ => panic!("{}: вид без примера", def.name),
        };
        set(&env.ctx, def.name, pair(), mine).await;
        assert_eq!(read(st), was, "{}: значение кругов увидели биржи", def.name);
        assert_eq!(read(&circle), st.circle_own(def.name), "{}", def.name);
        assert!(read(&circle).is_some(), "{}", def.name);
        let e = st.set(def.name, Scope::VenueDir("bingx:cex_dex".into()), Some(json!("7")), "тест").await;
        assert!(e.is_err(), "{}: значение у пары с биржей", def.name);
        seen += 1;
    }
    assert!(seen >= 28, "настроек со своим значением кругов: {seen}");
    // Прежние настройки пары взгляд кругов не меняет.
    set(&env.ctx, "money.max_per_trade_usd", pair(), json!("9")).await;
    assert_eq!(circle.resolve("money.max_per_trade_usd", Some(dex), None), None);
}
