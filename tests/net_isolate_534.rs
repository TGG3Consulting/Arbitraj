//! Файл: tests/net_isolate_534.rs
//! Что делает: решение 534 (шаг 9 плана сетей) — две сети в одном процессе изолированы: лимиты money.* сети (вкладка
//! сети), «в пути» своей сети, итог дня и лимит дня по сетям в валюте каждой сети (стоп только своей сети), пары
//! «биржа → биржа» своей сети; старая база (живая база BSC) — всё как раньше (вкладка сети не читается, общая сумма в
//! пути, общий итог и «Стоп» всей системы). Ядро t533_common (SQLite во временной папке, метка новой базы).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (limits_parts, daily_net, daily_limit, chain_run, day_pair, day_view), t533_common.
//! Моков нет: расчёт — код ядра на настройках теста.

mod t533_common;

use rust_decimal::Decimal;
use serde_json::json;

use arb::core::Core;
use arb::core::day_view::PairDay;
use arb::core::dry::Mode;
use arb::core::types::{Asset, ChainId, Direction};
use arb::core::{chain_run, daily_limit, daily_net, day_pair, limits_parts};
use arb::settings::scope::Scope;
use t533_common::{core, set, v};

const TWO: [(&str, &str, &str); 2] = [("bsc_dex", "bsc", "USDT"), ("base_dex", "base", "USDC")];

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn net(c: &str) -> ChainId {
    ChainId(c.into())
}

/// Направление биржа → DEX сети `c` (площадка DEX этой сети).
fn to_dex(c: &str, dex: &str) -> Direction {
    Direction {
        asset: Asset {
            chain: Some(net(c)),
            ticker: "SKATE".into(),
            contract: None,
        },
        buy_on: v("bingx"),
        sell_on: v(dex),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}

/// Лимиты денег: на сделку и в пути — вся система; на монету — у каждой сети своё на вкладке сети.
async fn limits(core: &Core) {
    let g = Scope::Global;
    set(core, "money.max_per_trade_usd", g.clone(), json!("1000")).await;
    set(core, "money.max_per_coin_usd", g.clone(), json!("999")).await;
    set(core, "money.max_in_transit_usd", g, json!("200")).await;
    set(
        core,
        "money.max_per_coin_usd",
        Scope::Venue("bsc_dex".into()),
        json!("100"),
    )
    .await;
    set(
        core,
        "money.max_per_coin_usd",
        Scope::Venue("base_dex".into()),
        json!("50"),
    )
    .await;
    // В пути: 80 по сети bsc.
    let mut ex = core.inner.exposure.lock().unwrap();
    ex.in_transit = d("80");
    ex.in_transit_net.insert(Some(net("bsc")), d("80"));
}

#[tokio::test]
async fn new_base_money_limits_are_per_network() {
    let core = core("isolate-534-money", true, "USDT", &[], &TWO).await;
    limits(&core).await;
    let bsc = limits_parts::parts(&core, &to_dex("bsc", "bsc_dex"), &Mode::Live).unwrap();
    let base = limits_parts::parts(&core, &to_dex("base", "base_dex"), &Mode::Live).unwrap();
    // Вкладка сети сильнее «всей системы»: у каждой сети своё число.
    assert_eq!(bsc.coin_left, d("100"));
    assert_eq!(base.coin_left, d("50"));
    // В пути — только деньги своей сети: перевод bsc не ест лимит base.
    assert_eq!(bsc.transit_left, d("120"));
    assert_eq!(base.transit_left, d("200"));
}

#[tokio::test]
async fn legacy_base_money_limits_as_before() {
    let core = core("isolate-534-money-old", false, "USDT", &[], &TWO).await;
    limits(&core).await;
    for (c, dex) in [("bsc", "bsc_dex"), ("base", "base_dex")] {
        let p = limits_parts::parts(&core, &to_dex(c, dex), &Mode::Live).unwrap();
        // Старая база: значение площадки DEX у этих настроек не читается, в пути — общая сумма (как раньше).
        assert_eq!(p.coin_left, d("999"), "{c}");
        assert_eq!(p.transit_left, d("120"), "{c}");
    }
}

/// Итог дня: −30 в сети bsc, −5 в сети base; лимит дня — вся система 20.
async fn day(core: &Core) {
    set(core, daily_net::SETTING, Scope::Global, json!("20")).await;
    let mut r = core.inner.risk.lock().unwrap();
    r.mode = arb::core::risk::Mode::Running;
    let pair = |x: &str| PairDay {
        final_usd: d(x),
        result_usd: d(x),
        ..PairDay::default()
    };
    r.day.final_usd = d("-35");
    r.day.result_usd = d("-35");
    r.day.pairs.insert("bingx:cex_dex@bsc".into(), pair("-30"));
    r.day.pairs.insert("bingx:cex_dex@base".into(), pair("-5"));
}

#[tokio::test]
async fn new_base_daily_total_and_stop_are_per_network() {
    let core = core("isolate-534-day", true, "USDT", &[], &TWO).await;
    day(&core).await;
    // Сетей две — общего лимита всей системы нет (итоги в разных валютах не складываются).
    let snap = core.inner.risk.lock().unwrap().day.clone();
    assert!(daily_limit::view(&core, &snap).is_none());
    let nets = daily_net::view(&core, &snap);
    assert_eq!(nets["bsc"].result_usd, d("-30"));
    assert_eq!(nets["bsc"].currency, "USDT");
    assert_eq!(nets["base"].result_usd, d("-5"));
    assert_eq!(nets["base"].currency, "USDC");
    // Лимит превышен только у bsc — стоп только сети bsc, base торгует, общий режим не тронут.
    let (stops, _) = daily_net::check(&core);
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0].0, "bsc");
    let mut r = core.inner.risk.lock().unwrap();
    assert_eq!(r.mode, arb::core::risk::Mode::Running);
    assert!(chain_run::refusal(&r, Ok(net("bsc"))).is_some());
    assert!(chain_run::refusal(&r, Ok(net("base"))).is_none());
    // Новый день снимает стоп сети.
    assert_eq!(daily_net::new_day(&mut r), vec!["bsc".to_string()]);
    assert!(chain_run::refusal(&r, Ok(net("bsc"))).is_none());
}

#[tokio::test]
async fn new_base_network_tab_limit_wins() {
    let core = core("isolate-534-day-tab", true, "USDT", &[], &TWO).await;
    day(&core).await;
    // У сети bsc на вкладке сети лимит 50 — убыток 30 не превышает; base — вся система 20.
    set(
        &core,
        daily_net::SETTING,
        Scope::Venue("bsc_dex".into()),
        json!("50"),
    )
    .await;
    let (stops, _) = daily_net::check(&core);
    assert!(stops.is_empty(), "{stops:?}");
    let r = core.inner.risk.lock().unwrap();
    assert_eq!(r.day.nets["bsc"].limit.as_ref().unwrap().max_usd, d("50"));
    assert_eq!(r.day.nets["base"].limit.as_ref().unwrap().max_usd, d("20"));
}

#[tokio::test]
async fn legacy_base_daily_total_as_before() {
    let core = core("isolate-534-day-old", false, "USDT", &[], &TWO).await;
    day(&core).await;
    let snap = core.inner.risk.lock().unwrap().day.clone();
    // Старая база: итога по сетям нет, общий лимит — вся система на общий итог (−35 из 20 — превышен).
    assert!(daily_net::view(&core, &snap).is_empty());
    assert!(daily_net::check(&core).0.is_empty());
    let l = daily_limit::view(&core, &snap).unwrap();
    assert!(l.exceeded);
    assert_eq!(l.loss_usd, d("35"));
    let (stop, _) = daily_limit::check(&core);
    assert!(stop.is_some());
    assert!(core.inner.risk.lock().unwrap().chain_off.is_empty());
}

#[tokio::test]
async fn cex_cex_pair_has_its_network_only_in_new_base() {
    let d = t533_common::dir(Some(net("base")));
    let new = core("isolate-534-pair", true, "USDT", &[], &TWO).await;
    assert_eq!(day_pair::of_direction(&new, &d), "mexc:cex_cex@base");
    assert_eq!(day_pair::label("mexc:cex_cex@base"), "MEXC → биржа (base)");
    let old = core("isolate-534-pair-old", false, "USDT", &[], &TWO).await;
    assert_eq!(day_pair::of_direction(&old, &d), "mexc:cex_cex");
}
