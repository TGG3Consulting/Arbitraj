//! Файл: tests/size_bounds_rules_644.rs
//! Что проверяет: решение 644 — границы объёма по правилам (size.bounds_by_rules) против прежней бисекции на полном расчёте
//! ядра (costs.rs) и записанных данных:
//! - BSC: стакан BingX и пул CAKE/USDT V2 двух дат, обе стороны, бюджеты от «меньше минимума» до глубины стакана, шагов
//!   бисекции хватает и не хватает, один шаг — границы, тексты отказов (402) и пороги те же, лучший объём не хуже;
//! - Ethereum: пулы 8 кандидатов Т11 (биржевая сторона — eth.rs);
//! - глубина DEX меньше бюджета и отказ у самой границы — прежний путь, итог прежний; отказ посреди отрезка — не хуже;
//! - котировок DEX меньше; кругам и «Упущено» настройка не достаётся.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{size_common, sieve_common, cands_common}, папка size_bounds_rules_644.

#[path = "size_bounds_rules_644/eth.rs"]
mod eth;
#[path = "size_bounds_rules_644/limited.rs"]
mod limited;
#[path = "size_bounds_rules_644/pair.rs"]
mod pair;
#[path = "size_bounds_rules_644/scene.rs"]
mod scene;

mod cands_common;
#[path = "size_common/cost_recording.rs"]
mod cost_recording;
mod route_common;
mod sieve_common;
mod size_common;
mod upper_common;

use std::sync::atomic::Ordering::Relaxed;

use arb::core::costs::Live;
use cost_recording::recording;
use limited::Limited;
use pair::{Sum, both, same};
use scene::{books, context, core, fewer, live, priced};
use sieve_common::Way;
use size_common::{Rec, curve::Dir, d};

const WAYS: [(Dir, Way); 2] = [
    (Dir::BingxToDex, Way::CexDex),
    (Dir::DexToBingx, Way::DexCex),
];

#[tokio::test]
async fn bsc_bounds_and_verdict_are_the_same() {
    let (fresh, gas) = recording().await;
    let old = Rec::load("rules-644").await;
    let core = core("bsc").await;
    let mut fails = String::new();
    for (dir, w) in WAYS {
        for shape in [(12, 3), (32, 1), (5, 3), (2, 1)] {
            let mut sum = Sum::default();
            for (date, rec) in [("23.11", &fresh), ("23.10", &old)] {
                let (frozen, cx) = (books(rec), context(rec, w));
                let src = priced(&core, &frozen, rec, &gas, w);
                let asked = || match w {
                    Way::CexDex => src.sell_quotes.load(Relaxed),
                    _ => src.buy_quotes.load(Relaxed),
                };
                for budget in ["3", "5", "6", "20", "50", "400", "5000", "20000"] {
                    let p = live(rec, dir, d(budget), shape);
                    let name = format!("{date} {dir:?} {budget} {shape:?}");
                    same(&cx, &src, &asked, &p, &name, &mut sum).await;
                    // Крупный шаг: на отрезке один-два объёма или ни одного.
                    let mut one = p.clone();
                    one.step = d("10");
                    same(
                        &cx,
                        &src,
                        &asked,
                        &one,
                        &format!("{name}, шаг 10"),
                        &mut sum,
                    )
                    .await;
                }
            }
            sum.ok();
            if shape == (12, 3) {
                fewer(
                    &sum,
                    if w == Way::CexDex { 70 } else { 90 },
                    &format!("{dir:?}"),
                );
            }
            fails.push_str(&sum.fails.join("\n"));
        }
    }
    // Сцены дошли до всех текстов решения 402.
    for text in [
        "даже наибольший объём",
        "(следующий шаг) уже больше возможного",
        "не подходит даже наименьший объём",
    ] {
        assert!(fails.contains(text), "нет отказа «{text}»:\n{fails}");
    }
}

#[tokio::test]
async fn dex_depth_and_gaps_are_not_worse() {
    let (rec, gas) = recording().await;
    let core = core("depth").await;
    let (frozen, cx) = (books(&rec), context(&rec, Way::CexDex));
    let p = live(&rec, Dir::BingxToDex, d("400"), (12, 3));
    let top = p.guess;
    let part = |x: &str| top * d(x);
    // (глубина пула, дыра, итог обязан быть ровно прежним).
    let cases = [
        (Some(part("0.3")), None, true),
        (Some(part("0.01")), None, true),
        (None, Some((part("0.9"), part("1.1"))), true),
        (None, Some((part("0.4"), part("0.6"))), false),
        (None, Some((part("0.05"), part("0.3"))), false),
    ];
    for (cap, hole, exact) in cases {
        let src = Limited {
            src: priced(&core, &frozen, &rec, &gas, Way::CexDex),
            cap,
            hole,
        };
        let asked = || src.src.sell_quotes.load(Relaxed);
        let (name, mut sum) = (format!("{cap:?} {hole:?}"), Sum::default());
        if exact {
            same(&cx, &src, &asked, &p, &name, &mut sum).await;
            sum.ok();
            continue;
        }
        let [old, new] = both(&cx, &src, &asked, &p, &mut sum).await;
        let (old, new) = (old.unwrap(), new.unwrap());
        assert!(new.choice.max_qty >= old.choice.max_qty, "{name}");
        assert!(new.best.profit >= old.best.profit, "{name}");
        assert!(new.best.invested <= p.budget, "{name}");
    }
}

/// Т11 № 5 (USDF): прежний верх 7,61, новый 50,11. Объём 7,62 DEX берёт, но сплит (quote/graph_split.rs) вернул
/// 10,850037967403895480038776406 из …407: сумма двух долей 8:2 потеряла последний знак Decimal.
const DUST: [&str; 1] = ["tests/data/t159_cands/ethereum/5 BingxToDex"];

#[tokio::test]
async fn ethereum_records_keep_bounds_and_verdict() {
    let core = core("eth").await;
    let mut sums = [Sum::default(), Sum::default()];
    for path in cands_common::records() {
        let c = cands_common::load(&path).await;
        let price = eth::price(&c).await;
        let (mut rec, gas) = recording().await;
        eth::scale(&mut rec, price);
        for (i, (dir, w)) in WAYS.into_iter().enumerate() {
            let (frozen, cx) = (books(&rec), context(&rec, w));
            let src = eth::Eth {
                live: Live {
                    core: &core,
                    src: Some(&frozen),
                },
                cand: &c,
                gas: &gas,
                sells: w == Way::CexDex,
                memo: Default::default(),
                asked: Default::default(),
            };
            let mut p = live(&rec, dir, d("50"), (12, 3));
            p.guess = p.budget / price;
            let name = format!("{} {dir:?}", path.display());
            let asked = || src.asked.load(Relaxed);
            same(&cx, &src, &asked, &p, &name, &mut sums[i]).await;
        }
    }
    Sum::all(&sums, &DUST);
    fewer(&sums[0], 75, "Т11 биржа → DEX");
    fewer(&sums[1], 95, "Т11 DEX → биржа");
}

/// Настройку читает только расчёт кандидата (size_source.rs WithMemory) и прогон записей (replay); предпроверка и refit
/// (Plain), круги и «Упущено» её не видят — на полном ядре это сверяет tests/size_bounds_decide_644.rs.
#[test]
fn only_the_candidate_reads_the_setting() {
    assert!(!arb::core::size_extra::Extra::default().by_rules);
    let read = |f: &str| std::fs::read_to_string(f).unwrap();
    let source = read("src/core/size_source.rs");
    let (before, after) = source.split_once("impl Kind for WithMemory").unwrap();
    assert!(!before.contains("size_rules::on("));
    assert_eq!(after.matches("size_rules::on(").count(), 1);
    for f in std::fs::read_dir("src/core").unwrap() {
        let f = f.unwrap().path();
        let name = f.file_name().unwrap().to_str().unwrap().to_string();
        if name.ends_with(".rs") && name != "size_source.rs" {
            let text = read(f.to_str().unwrap());
            assert!(!text.contains("size_rules::on("), "{name}");
        }
    }
}
