//! Файл: tests/size_loss_why_644.rs
//! Что проверяет: решение 644, часть Б — чем короткая проверка объясняет объём, который отклонила бы зря (size_loss_why.rs), и
//! что идёт в какой счётчик (size_loss_note.rs Sum), на полных расчётах записи CAKE 23.11 (биржа → DEX):
//! - price, sum, gas — только когда DEX вышел за предел; курс монеты газа сам по себе не нарушение;
//! - сменился пул маршрута или подорожал газ — block; пула нет в памяти ядра — unseen; чужой источник — rfq;
//! - неполный подбор не идёт в enough и open; проходящий объём среди посчитанных — found, а не enough.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{size_common, sieve_common}, size_bounds_rules_644/scene.rs.

#[allow(dead_code)]
#[path = "size_bounds_rules_644/pair.rs"]
mod pair;
#[allow(dead_code)]
#[path = "size_bounds_rules_644/scene.rs"]
mod scene;

#[path = "size_common/cost_recording.rs"]
mod cost_recording;
mod sieve_common;
mod size_common;

use alloy_primitives::B256;
use arb::core::costs::{Calc, evaluate_with};
use arb::core::profit::Verdict;
use arb::core::size_loss::Witness;
use arb::core::size_loss_judge::moved;
use arb::core::size_loss_note::Sum;
use arb::core::size_loss_run::{Held, Loss};
use arb::core::size_loss_why::{Past, why, worst};
use arb::core::types::{RouteMode, VenueId};
use arb::gateway::events::MarketEvent;
use chrono::{Duration, Utc};
use cost_recording::recording;
use rust_decimal::Decimal;
use scene::{books, context, core, priced};
use sieve_common::Way;
use size_common::d;

/// Полные расчёты записи на трёх объёмах.
async fn calcs(name: &str) -> Vec<Calc> {
    let (rec, gas) = recording().await;
    let core = core(name).await;
    let (snap, cx) = (books(&rec), context(&rec, Way::CexDex));
    let src = priced(&core, &snap, &rec, &gas, Way::CexDex);
    let mut out = vec![];
    for q in ["100", "300", "1000"] {
        out.push(evaluate_with(&cx, d(q), &src).await.unwrap());
    }
    out
}

fn seen(c: &Calc) -> Witness {
    Witness::of(c, true).unwrap()
}

fn past(class: &'static str) -> Past {
    Past { class, mode: None }
}

#[tokio::test]
async fn reason_names_what_went_past_the_limit() {
    let at = calcs("why").await;
    let w = [seen(&at[0]), seen(&at[2])];
    let class = |g: &Witness| why(&w, true, Some(g), |_| None).class;
    // Объём между свидетелями и сами свидетели — в пределах.
    for c in &at {
        assert_eq!(class(&seen(c)), "market");
    }
    let mut better = seen(&at[1]);
    better.cash *= d("1.1");
    assert_eq!(class(&better), "price");
    // Тот же вышедший за предел объём, но маршрут сменился или цену дал не свой маршрутизатор.
    for state in ["block", "unseen"] {
        assert_eq!(why(&w, true, Some(&better), |_| Some(state)).class, state);
    }
    better.mode = Some(RouteMode::Rfq(B256::ZERO));
    let rfq = why(&w, true, Some(&better), |_| Some("block"));
    assert_eq!((rfq.class, rfq.mode), ("rfq", better.mode));
    let mut more = seen(&at[2]);
    more.qty -= d("0.001");
    more.cash += d("0.001");
    assert_eq!(class(&more), "sum");
    assert_eq!(why(&w, true, None, |_| None).class, "market");
}

#[tokio::test]
async fn gas_is_compared_in_its_own_coin() {
    let at = calcs("gas").await;
    let priced = |c: &Calc| Witness {
        tariff: Some(Decimal::ONE),
        ..seen(c)
    };
    let w = [priced(&at[0]), priced(&at[2])];
    let class = |g: &Witness| why(&w, true, Some(g), |_| None).class;
    // Курс монеты газа упал: чистая сумма свидетеля стала лучше, а маршрут тот же.
    let mut rate = w[0].clone();
    rate.gas /= Decimal::TWO;
    assert_eq!(class(&rate), "market");
    // Подешевела единица газа — тоже не маршрут.
    let mut cheap = w[0].clone();
    (cheap.gas, cheap.coin) = (cheap.gas / Decimal::TWO, cheap.coin / Decimal::TWO);
    cheap.tariff = Some(d("0.5"));
    assert_eq!(class(&cheap), "market");
    // Маршрут длиннее при той же цене единицы — газ; подорожала единица — блок.
    let mut long = priced(&at[1]);
    (long.gas, long.coin) = (long.gas * Decimal::TEN, long.coin * Decimal::TEN);
    assert_eq!(class(&long), "gas");
    long.tariff = Some(Decimal::TEN);
    assert_eq!(class(&long), "block");
}

#[tokio::test]
async fn route_change_is_read_from_its_own_pools() {
    let (rec, _) = recording().await;
    let core = core("moved").await;
    let since = Utc::now();
    let mut got = seen(&calcs("route").await[0]);
    let dex = VenueId("bsc_dex".into());
    // Котировка без маршрута: судить не по чему.
    assert_eq!(moved(&core, &dex, since, &got), None);
    let mut pool = rec.pool.pool.clone();
    got.pools = vec![pool.reference.clone()];
    assert_eq!(moved(&core, &dex, since, &got), Some("unseen"));
    for (shift, want) in [(-1, None), (1, Some("block"))] {
        pool.received_at = since + Duration::seconds(shift);
        let ev = MarketEvent::Pool(pool.clone());
        core.inner.market.write().unwrap().apply(ev);
        assert_eq!(moved(&core, &dex, since, &got), want);
    }
}

#[tokio::test]
async fn every_answer_goes_to_its_own_counter() {
    let accept = Verdict::Accept(calcs("sum").await.remove(0));
    let reject = Verdict::Reject {
        reason: "ниже порога".into(),
        best: None,
    };
    let held = |loss, cut, found| Held {
        loss,
        added: 2,
        cut,
        found,
    };
    let enough = || Loss::Enough(vec![], true);
    let mut s = Sum::default();
    for (h, v, taken) in [
        (held(enough(), None, None), &reject, None),
        (held(Loss::Open, None, None), &reject, None),
        (held(Loss::Open, None, None), &accept, None),
        (held(Loss::Na("ride"), Some("stop"), None), &reject, None),
        (held(enough(), Some("early"), None), &reject, None),
        (held(Loss::Open, Some("capped"), None), &reject, None),
        (
            held(enough(), Some("soft"), Some(past("price"))),
            &reject,
            None,
        ),
        (held(enough(), None, None), &accept, Some(past("block"))),
    ] {
        s.add(&h, v, taken);
    }
    assert_eq!((s.enough, s.open, s.accepted, s.added), (1, 1, 1, 16));
    assert_eq!(s.na, [("ride", 1)].into());
    assert_eq!(s.cut, [("early", 1), ("capped", 1)].into());
    assert_eq!(s.found, [("price", 1)].into());
    assert_eq!(s.wrong, [("block", 1)].into());
    // Из нескольких проходящих объёмов называется промах посылки, а не рынок.
    let all = ["market", "block", "sum"].map(past);
    assert_eq!(worst(all.into_iter()), Some(past("sum")));
    assert!(!past("block").loud() && past("rfq").loud());
}
