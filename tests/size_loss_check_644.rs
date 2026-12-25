//! Файл: tests/size_loss_check_644.rs
//! Что проверяет: решение 644, часть Б — короткая проверка убытка (size.loss_check = count), на записанных стаканах BingX и
//! пулах CAKE/USDT V2 двух дат полным расчётом ядра с газом:
//! - «хватило бы» не говорится, если на плотной сетке отрезка есть объём, проходящий пороги, — при любых порогах вокруг
//!   лучшей прибыли; при высоком пороге — говорится;
//! - причина расхождения (size_loss_note.rs why): price, sum, gas — только когда DEX вышел за предел, иначе market;
//! - объёмы проверки — оба конца отрезка и не больше двух новых; режим один — count, ставит проверку только candidates.rs.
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
mod route_common;
mod sieve_common;
mod size_common;

use arb::core::costs::{Calc, evaluate_with};
use arb::core::size_loss::{Witness, enough, volumes};
use arb::core::size_loss_note::why;
use arb::core::size_loss_run::NAME;
use arb::core::types::Side;
use arb::settings::scope::Scope;
use cost_recording::recording;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use scene::{books, context, core, priced};
use sieve_common::{Books, Way, covers, frozen, grid};
use size_common::{Rec, d};

#[test]
fn volumes_go_down_from_the_bound() {
    assert_eq!(volumes(1, 1000), [1, 10, 100, 1000]);
    assert_eq!(volumes(7, 7), [7]);
    assert_eq!(volumes(5, 6), [5, 6]);
    let v = volumes(335_880, 7_920_666);
    assert_eq!((v.len(), v[0], v[3]), (4, 335_880, 7_920_666));
}

#[tokio::test]
async fn enough_never_hides_a_passing_volume() {
    let (fresh, gas) = recording().await;
    let old = Rec::load("loss-644").await;
    let core = core("loss").await;
    let (mut yes, mut no) = (0, 0);
    for (date, rec) in [("23.11", &fresh), ("23.10", &old)] {
        for w in [Way::CexDex, Way::DexCex] {
            for share in [None, Some(d("0.39"))] {
                let mut cx = context(rec, w);
                cx.closure_share = share;
                let snap = books(rec);
                let src = priced(&core, &snap, rec, &gas, w);
                let sides = Books {
                    a: frozen(rec, Side::Buy),
                    b: frozen(rec, Side::Sell),
                };
                let (bound, _) = Box::pin(covers(&core, rec, w, &cx, &sides, None)).await;
                let mut pts: Vec<Calc> = vec![];
                for q in grid(rec, 200) {
                    pts.extend(evaluate_with(&cx, q, &src).await);
                }
                let step = rec.pair.step_size;
                let n = |c: &Calc| (c.qty / step).to_u64().unwrap();
                for top in [pts.len() / 8, pts.len() / 3, pts.len() - 1] {
                    let inside = &pts[..=top];
                    let end = pts[top].qty;
                    let mut seen = vec![];
                    for v in volumes(n(&pts[0]), n(&pts[top])) {
                        let c = evaluate_with(&cx, Decimal::from(v) * step, &src).await;
                        seen.push(Witness::of(&c.unwrap(), w == Way::CexDex).unwrap());
                    }
                    let best = inside.iter().map(|c| c.profit_usd).max().unwrap();
                    for add in ["-1", "-0.01", "0", "0.01", "0.1", "0.5", "5", "1000000"] {
                        let min = (best + d(add), Decimal::ZERO);
                        let e = enough(&bound, &cx, w == Way::CexDex, &seen, end, min).unwrap();
                        let pass = |c: &Calc| c.profit_usd >= min.0 && c.profit_pct >= min.1;
                        let any = inside.iter().any(pass);
                        assert!(!(e && any), "{date} {w:?} {share:?} до {end}, порог +{add}");
                        yes += u32::from(e);
                        no += u32::from(!e);
                    }
                }
            }
        }
    }
    println!("хватило {yes}, не хватило {no}");
    assert!(yes > 24 && no > 0, "хватило {yes}, не хватило {no}");
}

#[tokio::test]
async fn reason_names_what_went_past_the_limit() {
    let (rec, gas) = recording().await;
    let core = core("why").await;
    let (snap, cx) = (books(&rec), context(&rec, Way::CexDex));
    let src = priced(&core, &snap, &rec, &gas, Way::CexDex);
    let mut at = vec![];
    for q in ["100", "300", "1000"] {
        at.push(evaluate_with(&cx, d(q), &src).await.unwrap());
    }
    let w: Vec<Witness> = [&at[0], &at[2]]
        .map(|c| Witness::of(c, true).unwrap())
        .to_vec();
    // Объём между свидетелями и сами свидетели — в пределах.
    for c in &at {
        assert_eq!(why(&w, true, c), "market");
    }
    let mut better = at[1].clone();
    better.proceeds *= d("1.1");
    assert_eq!(why(&w, true, &better), "price");
    let mut more = at[2].clone();
    more.qty -= rec.pair.step_size;
    more.proceeds += d("0.001");
    assert_eq!(why(&w, true, &more), "sum");
    let mut costly = at[1].clone();
    for l in costly.costs.iter_mut().filter(|l| l.stage == "B") {
        l.usdt = l.usdt.map(|u| u * d("10"));
    }
    assert_eq!(why(&w, true, &costly), "gas");
}

#[tokio::test]
async fn only_candidates_count_and_there_is_no_on() {
    let ctx = route_common::ctx().await;
    for (v, ok) in [("count", true), ("on", false)] {
        let v = Some(serde_json::json!(v));
        let r = ctx.settings.set(NAME, Scope::Global, v, "тест").await;
        assert_eq!(r.is_ok(), ok);
    }
    let read = |f: &str| std::fs::read_to_string(format!("src/core/{f}")).unwrap();
    let source = read("size_source.rs");
    let (before, after) = source.split_once("impl Kind for WithMemory").unwrap();
    assert!(!before.contains("size_loss_run::active("));
    assert_eq!(after.matches("size_loss_run::active(").count(), 1);
    for e in std::fs::read_dir("src/core").unwrap() {
        let f = e.unwrap().file_name().into_string().unwrap();
        if f.ends_with(".rs") && f != "candidates.rs" {
            assert!(!read(&f).contains("size_loss_run::watch("), "{f}");
        }
    }
    assert!(read("candidates.rs").contains("size_loss_run::watch(core, d, size_topup::decide("));
}
