//! Файл: tests/core_size_audit_602.rs
//! Что проверяет: решение 602 (И5 критики) — сверка после ответа и допуск search на записанных данных
//! (tests/sieve_common: стакан BingX CAKE-USDT, пул CAKE/USDT V2; полный расчёт costs.rs):
//! - точки сверки (концы, соседи, середины — size_check.rs audit_steps) считаются сверх предела N, и на каждом типе
//!   направления сверка РАБОЧЕГО объёма тесная (верх − расчёт ≤ g), вид пула — по маршруту;
//! - верх с ошибкой сверка ловит: постоянной (газ завышен на 0,5) и пропорциональной (верх курса DEX или доля выручки
//!   занижены на 0,2 %); доля выручки — уже у рабочего объёма;
//! - тесной считается только сверка рабочего объёма (прежнего или лучшего), не малого и не на нижнем крае отрезка;
//! - search действует только при заданном пороге, достаточном числе тесных сверок по КАЖДОМУ виду набора и без нарушений.
//!
//! Газ — параметр сценария. Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_check, size_cover, size_bound_note, size_ready, size_mode}, tests/cover_common.

mod cover_common;
mod sieve_common;
mod size_common;

use std::collections::BTreeMap;
use std::sync::Arc;

use arb::core::bound::{Buy, Sell};
use arb::core::costs::Live;
use arb::core::frozen::Frozen;
use arb::core::size_bound_note::route_kinds;
use arb::core::size_check::audit_steps;
use arb::core::size_cover::{Goal, Run};
use arb::core::size_mode::{Mode, Rule};
use arb::core::size_ready::{lack_in, lack_sieve_in};
use arb::core::size_upper::Upper;
use arb::core::types::Side;
use cover_common::{Scene, calc, net};
use rust_decimal::Decimal;
use sieve_common::{Books, Src, Way, covers, cx, frozen};
use size_common::{Rec, d};

#[tokio::test]
async fn audit_is_tight_and_sees_a_wrong_upper() {
    let dir = std::env::temp_dir().join(format!("arb_audit_602_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = sieve_common::core(&dir).await;
    let rec = Rec::load("audit-602").await;
    let fz = Frozen {
        a: arb::core::ask::View::over(Arc::new(frozen(&rec, Side::Buy))),
        b: arb::core::ask::View::over(Arc::new(frozen(&rec, Side::Sell))),
        at: chrono::Utc::now(),
        decided: None,
    };
    let depth: Decimal = rec.asks.iter().map(|l| l.qty).sum();
    let step = (depth / Decimal::from(300) / rec.pair.step_size).floor() * rec.pair.step_size;
    let gap = d("0.05");
    for w in [Way::CexDex, Way::DexCex, Way::CexCex] {
        let c = cx(&rec, w, d("0.0005"), d("1"));
        let books = Books {
            a: frozen(&rec, Side::Buy),
            b: frozen(&rec, Side::Sell),
        };
        let (bound, _) = Box::pin(covers(&core, &rec, w, &c, &books, None)).await;
        let dex = w != Way::CexCex;
        let gas = if dex { d("0.3") } else { d("0") };
        // Ошибка верха при прежнем расчёте: лишний газ; доля, на которую занижены верх курса DEX и выручка.
        let (no, part) = (d("0"), d("0.002"));
        for (more, rho, kappa) in [
            (no, no, no),
            (d("0.5"), no, no),
            (no, part, no),
            (no, no, part),
        ] {
            if !dex && more + rho > no {
                continue;
            }
            let right = (more + rho + kappa).is_zero();
            let mut g = Scene {
                cx: &c,
                src: Src {
                    live: Live {
                        core: &core,
                        src: Some(&fz),
                    },
                    rec: &rec,
                    dex_a: w == Way::DexCex,
                    dex_b: w == Way::CexDex,
                },
                net: net(&rec, w, gas + more),
                gas,
                free: true,
                evals: 0,
            };
            let mut ok = Vec::new();
            for n in 1..=300u64 {
                if calc(&c, &g.src, gas, Decimal::from(n) * step)
                    .await
                    .is_some()
                {
                    ok.push(n);
                }
            }
            let (lo, hi) = (ok[0], ok[ok.len() - 1]);
            let n = ok[ok.len() / 3];
            let steps = audit_steps(lo, hi, n);
            // Порог недостижим: всё закрыто сразу, считаются только прежний объём и точки сверки.
            let goal = Goal {
                min_usd: d("1000000"),
                min_pct: d("-100"),
                gap,
                extra: 1,
            };
            let mut b = bound.clone();
            b.kappa *= Decimal::ONE - kappa;
            if let Buy::Dex { rho: r } = &mut b.buy {
                *r *= Decimal::ONE - rho;
            }
            if let Sell::Dex { rho: r } = &mut b.sell {
                *r *= Decimal::ONE - rho;
            }
            let mut up = Upper::new(b, &c, gas + more).expect("верх");
            let r = Run::new(&mut g, &mut up, step, goal)
                .cover((lo, hi), Some(n), &steps)
                .await;
            let all: Vec<_> = r
                .seen
                .iter()
                .map(|s| (s.n, s.upper - s.spot.profit))
                .collect();
            println!("{w:?} ошибка {more} / {rho} / {kappa}: запас {all:?}");
            assert!(r.stop.is_none() && r.evals == 1, "{w:?}: {:?}", r.stop);
            assert!(r.seen.len() > 5 && g.evals > 5, "{w:?}: сверено мало");
            assert_eq!(r.broken.is_some(), !right, "{w:?}: {:?}", r.broken);
            assert_eq!((r.start, r.seen[0].n), (Some(n), n));
            assert!(kappa.is_zero() || r.seen[0].upper < r.seen[0].spot.profit);
            if right {
                let kind = vec![if dex { "v2" } else { "book" }];
                assert_eq!(route_kinds(&r, gap), (kind.clone(), kind.clone()), "{w:?}");
                // Рабочий объём на нижнем крае тесен сам по себе — пустая сверка; на верхнем — считается.
                let edge = |n: u64| {
                    let s = r.seen.iter().find(|s| s.n == n).expect("край сверен");
                    assert!(s.upper - s.spot.profit <= gap, "{w:?}: край {n} не тесный");
                    let mut e = r.clone();
                    (e.start, e.star) = (Some(n), Some((n, s.spot.profit)));
                    route_kinds(&e, gap).1
                };
                assert_eq!((edge(lo), edge(hi)), (vec![], kind.clone()), "{w:?}");
                // Рабочий объём не тесный — тесные прочие точки ничего не дают.
                let mut far = r.clone();
                far.seen[0].upper += Decimal::ONE;
                assert_eq!(route_kinds(&far, gap), (kind, vec![]), "{w:?}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_needs_tight_checks_of_every_kind() {
    let counts = |v: &[(&str, u64)]| -> BTreeMap<String, u64> {
        v.iter().map(|(k, n)| (k.to_string(), *n)).collect()
    };
    let good = counts(&[
        ("cex_dex v2 tight", 300),
        ("cex_dex v3 tight", 299),
        ("cex_dex v3 checked", 5_000),
        ("cycle v2 tight", 400),
        ("cycle v2 violation", 1),
    ]);
    let lack = |need, way: &str, kinds: &[&str]| lack_in(&good, need, way, kinds);
    // Усиленному отсеву мало тесных сверок: живой отсев должен быть сверен на каждый вид.
    let none = lack_sieve_in(&good, Some(300), "cex_dex", &["v2"]).expect("живой не сверен");
    assert!(none.contains("live_checked"), "{none}");
    let mut live = good.clone();
    live.insert("cex_dex v2 live_checked".into(), 1);
    assert_eq!(lack_sieve_in(&live, Some(300), "cex_dex", &["v2"]), None);
    assert!(lack_sieve_in(&live, Some(300), "cex_dex", &["v2", "v3"]).is_some());
    assert_eq!(lack(Some(300), "cex_dex", &["v2"]), None);
    let few = lack(Some(300), "cex_dex", &["v2", "v3"]).expect("v3 сверен мало");
    assert!(few.contains("299 из 300"), "{few}");
    assert!(lack(Some(300), "dex_cex", &["v2"]).is_some(), "другой тип");
    let bad = lack(Some(300), "cycle", &["v2"]).expect("нарушение");
    assert!(bad.contains("нарушений 1"), "{bad}");
    let unset = lack(None, "cex_dex", &["v2"]).expect("порог не задан");
    assert!(unset.contains("size.bound_min_tight"), "{unset}");
    assert!(lack(Some(300), "cex_dex", &[]).is_some(), "виды неизвестны");
    let rule = Rule {
        mode: Mode::Record,
        gap: None,
        extra: Some(8),
        need: None,
    };
    assert_eq!(rule.missing(), "size.bound_gap_usd");
    assert_eq!(rule.topup(), None);
}
