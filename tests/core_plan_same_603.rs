//! Файл: tests/core_plan_same_603.rs
//! Что проверяет: сторож Т4 (t159 рев.1), вторая часть — настройки t159 не заданы ⇒ JSON расчёта и плана прежние:
//! - Calc (полный расчёт costs.rs с выбором объёма) трёх направлений на записи CAKE (tests/sieve_common) — подбор новым
//!   кодом и дословной копией ветки 7c508a512 (tests/size_base), с порогом %, полом 337 и без;
//! - CyclePlan и причины отказа плана цикла (режим кошелька) на записанных пулах (tests/cycle_common) — core/
//!   cycle_finish.rs против дословного хвоста прежнего плана (tests/size_base/plan.rs); новых полей в JSON нет;
//! - режим займа: текст показывает чистую прибыль ПОСЛЕ комиссии займа.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_search, size_curve, cycle_finish}, tests/{size_base, sieve_common, cycle_common}.

mod cycle_common;
mod route_common;
mod sieve_common;
mod size_base;
mod size_common;

use std::sync::Arc;

use arb::core::costs::Live;
use arb::core::cycle_finish::{End, finish};
use arb::core::frozen::Frozen;
use arb::core::size::{Curve, Params};
use arb::core::size_curve::SourceCurve;
use arb::core::size_memo::Memo;
use arb::core::size_search::search;
use arb::core::types::{DexAccountId, DexCycle, Side, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::quote::flash_book::Fee;
use cycle_common::{RecCycle, Scene};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sieve_common::{Src, Way, cx, frozen};
use size_common::{Rec, d};

async fn base<C: Curve>(c: &mut C, p: &Params) -> Result<size_base::Base<C::Data>, String> {
    let mut m = Memo::new(c, p.step, p.budget, p.max_evals).with_gate(p.ext.min_usd, p.ext.min_pct);
    let r = size_base::search_in(&mut m, p).await;
    r.map_err(|e| e.to_string())
}

/// Время котировки у двух расчётов разное — из сверки вынимается. Ошибок нет.
fn timeless(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.remove("at");
            m.values_mut().for_each(timeless);
        }
        Value::Array(a) => a.iter_mut().for_each(timeless),
        _ => {}
    }
}

#[tokio::test]
async fn calc_json_is_the_same() {
    let dir = std::env::temp_dir().join(format!("arb_plan_603_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = sieve_common::core(&dir).await;
    let rec = Rec::load("plan-603").await;
    let fz = Frozen {
        a: arb::core::ask::View::over(Arc::new(frozen(&rec, Side::Buy))),
        b: arb::core::ask::View::over(Arc::new(frozen(&rec, Side::Sell))),
        at: chrono::Utc::now(),
        decided: None,
    };
    let mut n = 0;
    for w in [Way::CexDex, Way::DexCex, Way::CexCex] {
        let c = cx(&rec, w, d("0.0005"), d("1"));
        let live = || Live {
            core: &core,
            src: Some(&fz),
        };
        let src = Src {
            live: live(),
            rec: &rec,
            dex_a: w == Way::DexCex,
            dex_b: w == Way::CexDex,
        };
        for budget in [20u32, 200, 1000] {
            let way = size_common::curve::Dir::BingxToDex;
            let mut p = size_common::params(&rec, way, budget.into());
            for (floor, pct) in [
                (None, None),
                (Some(d("-1000")), Some(d("-0.5"))),
                (Some(d("1000")), None),
            ] {
                (p.early_floor, p.ext.min_pct) = (floor, pct);
                p.ext.min_usd = Some(d("-1"));
                let mut k = SourceCurve { cx: &c, src: &src };
                let new = search(&mut k, &p).await.map_err(|e| e.to_string());
                let old = base(&mut k, &p).await;
                let text = |mut calc: arb::core::costs::Calc, choice| {
                    calc.size = Some(choice);
                    let mut v = serde_json::to_value(calc).unwrap();
                    timeless(&mut v);
                    v.to_string()
                };
                let new = new.map(|f| (text(f.best.data, f.choice), f.early));
                let old = old.map(|f| (text(f.best.data, f.choice), f.early));
                n += usize::from(new.is_ok());
                assert_eq!(new, old, "{w:?} {budget} {floor:?} {pct:?}");
            }
        }
    }
    assert!(n > 12, "расчётов мало: {n}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn cycle() -> DexCycle {
    serde_json::from_value(json!({
        "venue": "bsc_dex", "base": route_common::USDT, "base_ticker": "USDT", "input": "1", "output": "1",
        "gross_profit": "0", "gas_units": 0, "gas_bnb": "0", "tip_bnb": "0", "bnb_cost": "0", "bnb_cost_in_base": null,
        "net_profit": null, "hops": [], "executable": true, "exec_note": null, "block": 0
    }))
    .unwrap()
}

#[tokio::test]
async fn cycle_plan_json_and_refusals_are_the_same() {
    let s = Scene::load().await;
    let set = &s.ctx().settings;
    let margin = set.set(
        "size.early_exit_margin_usd",
        Scope::Global,
        Some(json!("0.5")),
        "тест",
    );
    margin.await.unwrap();
    let (c, cap, wallet) = (cycle(), d("50000"), d("60000"));
    assert_eq!(c.venue, VenueId("bsc_dex".into()));
    let (mut plans, mut refusals) = (0, 0);
    for k in [1, 1000] {
        for (name, legs) in s.cycles(k) {
            for fee in [Fee::Zero, Fee::Bps(30)] {
                let mut r = RecCycle {
                    ctx: s.ctx(),
                    legs: &legs,
                    cost: d("0.05"),
                    fee,
                    loan_in_goal: true,
                    evals: 0,
                };
                for (min, floor) in [
                    ("0.3", None),
                    ("100000", None),
                    ("100000", Some(d("99999.5"))),
                ] {
                    let mut p = cycle_common::params(cap);
                    p.early_floor = floor;
                    let limits = (d(min), d("0.5"));
                    let end = End {
                        cycle: &c,
                        physical_cash: None,
                        account: DexAccountId("w1".into()),
                        cap,
                        wallet,
                        ledger_rate: Decimal::ONE,
                        limits,
                        cash: "USDT",
                    };
                    let found = search(&mut r, &p).await.expect("подбор");
                    let net = found.best.data.net_base - found.best.data.loan_fee_base;
                    let new = finish(set, found, end).map(|x| serde_json::to_string(&x).unwrap());
                    if fee != Fee::Zero {
                        // Режим займа: сумма после комиссии — и в плане, и в отказе (раньше — до неё).
                        let text = new.unwrap_or_else(|e| e);
                        assert!(
                            floor.is_some() || text.contains(&net.to_string()),
                            "{name}: {text}"
                        );
                        continue;
                    }
                    let old = base(&mut r, &p).await.expect("подбор");
                    let old =
                        size_base::plan::finish(set, old, &c, false, (cap, wallet), limits, "USDT");
                    let old = old.map(|x| serde_json::to_string(&x).unwrap());
                    assert_eq!(new, old, "{name} ÷{k} {min}");
                    match new {
                        Ok(t) => {
                            assert!(!t.contains("proof") && !t.contains("loan_limits"), "{t}");
                            plans += 1;
                        }
                        Err(_) => refusals += 1,
                    }
                }
            }
        }
    }
    println!("планов {plans}, отказов {refusals}");
    assert!(plans >= 5 && refusals >= 10);
}
