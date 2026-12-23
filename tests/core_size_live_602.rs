//! Файл: tests/core_size_live_602.rs
//! Что проверяет: решение 602 (И11 критики) — сверка живого усиленного отсева со снимком (core/size_live.rs judge) на
//! записанных данных (tests/sieve_common: стакан BingX CAKE-USDT, пул CAKE/USDT V2; полный расчёт costs.rs). Порог —
//! лучшая прибыль расчёта, то есть проходящий объём есть:
//! - живая сторона DEX та же — не отсёк бы;
//! - газ живой стороны завышен — отсёк бы: нарушение;
//! - верх курса или газ в монетах другой — рынок сдвинулся, сравнения нет;
//! - дрогнул только курс газовой монеты — сравнение есть, газ берётся меньший из двух.
//!
//! Газ — параметр сценария (в записи его нет). Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_live, size_upper}, tests/sieve_common.

mod sieve_common;
mod size_common;

use arb::core::size_live::{Live, Outcome, judge};
use arb::core::size_upper::Upper;
use arb::core::types::Side;
use arb::gateway::rate_bound::DexBound;
use rust_decimal::Decimal;
use sieve_common::{Books, Way, covers, cx, dex_bound, frozen};
use size_common::{Rec, d};

#[tokio::test]
async fn live_sieve_against_a_passing_volume() {
    let dir = std::env::temp_dir().join(format!("arb_live_602_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = sieve_common::core(&dir).await;
    let rec = Rec::load("live-602").await;
    for w in [Way::CexDex, Way::DexCex, Way::CexCex] {
        let c = cx(&rec, w, d("0.0005"), d("1"));
        let books = Books {
            a: frozen(&rec, Side::Buy),
            b: frozen(&rec, Side::Sell),
        };
        let (bound, pts) = Box::pin(covers(&core, &rec, w, &c, &books, None)).await;
        let run = |was: &Live, now: &Live, min| judge(&c, (was, now), bound.clone(), min);
        let best = pts.iter().map(|x| x.1).max().unwrap();
        if w == Way::CexCex {
            let none = Live(None);
            assert_eq!(run(&none, &none, (best, d("-100"))), Outcome::Passed);
            continue;
        }
        // Газ: 0,0005 монеты газа ≈ 0,3 USDT.
        let side = DexBound {
            gas: d("0.0005"),
            ..dex_bound(&rec, w == Way::CexDex)
        };
        let live = |b: &DexBound, usd: Decimal| Live(Some((b.clone(), usd)));
        let gas = d("0.3");
        let min = (best - gas, d("-100"));
        let same = live(&side, gas);
        assert_eq!(run(&same, &same, min), Outcome::Passed, "{w:?}");
        // Завышенный газ: верх всей кривой опускается ниже порога.
        let up = Upper::new(bound.clone(), &c, Decimal::ZERO).unwrap();
        let top = up.max(Decimal::ZERO, up.q_hi().unwrap(), None).unwrap().u;
        let wrong = live(&side, top - min.0 + Decimal::ONE);
        let out = run(&wrong, &wrong, min);
        assert!(matches!(out, Outcome::Cut(_)), "{w:?}: {out:?}");
        // Дрогнул курс газовой монеты: газ — меньший из двух, порядок не важен.
        assert_eq!(run(&same, &wrong, min), Outcome::Passed, "{w:?}");
        assert_eq!(run(&wrong, &same, min), Outcome::Passed, "{w:?}");
        // Другой верх курса или газ в монетах — рынок сдвинулся.
        let rho = DexBound {
            rho: side.rho * d("1.000001"),
            ..side.clone()
        };
        let coins = DexBound {
            gas: d("0.0006"),
            ..side.clone()
        };
        for other in [rho, coins] {
            let out = run(&wrong, &live(&other, gas), min);
            assert_eq!(out, Outcome::Moved, "{w:?}");
        }
        assert_eq!(run(&same, &Live(None), min), Outcome::Moved, "{w:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
