//! Файл: tests/core_size_upper_602.rs
//! Что проверяет: решение 602 (t159 рев.1, Т2) — верх прибыли с газом обмена и долей закрытия (core/size_upper.rs,
//! sieve_more.rs verdict) на записанных данных (tests/sieve_common: стакан BingX CAKE-USDT, пул CAKE/USDT V2):
//! - U(q) ≥ прибыли ПОЛНОГО расчёта (costs.rs evaluate_with) минус газ сценария на плотной сетке, по трём направлениям,
//!   при доле закрытия нет / 0 / 0,39 / 1 (с комиссией продажи — множитель выручки не меньше 0), keep = 1 и < 1;
//! - U не выше границы 372, а с долей закрытия и газом — ниже её;
//! - наибольшее на отрезке ≥ каждой точки отрезка; отсев не отсекает там, где хоть одна точка сетки проходит пороги, и
//!   отсекает больше, чем 372;
//! - наименьший газ (quote/bound_gas.rs least) и низ цены газа (gas_low.rs low): нет данных хоть у одного — не вычитаем.
//!
//! Газ — параметр сценария (в записи его нет). Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_upper, sieve_more, gas_low}, arb::venues::bsc_dex::quote::bound_gas, sieve_common.

mod sieve_common;
mod size_common;

use alloy_primitives::U256;
use arb::core::sieve_more::verdict;
use arb::core::size_upper::Upper;
use arb::core::types::Side;
use arb::venues::bsc_dex::quote::bound_gas::{least, white};
use rust_decimal::Decimal;
use sieve_common::{Books, Way, covers, cx, frozen};
use size_common::{Rec, d};

#[tokio::test]
async fn upper_covers_full_calc_with_gas_and_closure() {
    let dir = std::env::temp_dir().join(format!("arb_upper_602_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = sieve_common::core(&dir).await;
    let rec = Rec::load("upper-602").await;
    let (mut lower, mut more, mut cuts) = (0, 0, 0);
    for w in [Way::CexDex, Way::DexCex, Way::CexCex] {
        for (sigma, share) in [
            (d("0"), None),
            (d("0.0005"), Some(d("0"))),
            (d("0"), Some(d("0.39"))),
            (d("0.0005"), Some(d("1"))),
            (d("0.05"), Some(d("0.39"))),
        ] {
            let mut c = cx(&rec, w, sigma, d("1"));
            c.closure_share = share;
            let books = Books {
                a: frozen(&rec, Side::Buy),
                b: frozen(&rec, Side::Sell),
            };
            let (bound, pts) = Box::pin(covers(&core, &rec, w, &c, &books, None)).await;
            // У биржа ↔ биржа газа обмена DEX нет.
            let gas = if w == Way::CexCex { d("0") } else { d("0.3") };
            let up = Upper::new(bound.clone(), &c, gas).expect("верх");
            for (i, (q, p, _)) in pts.iter().enumerate() {
                let (u, _) = up.at(*q).expect("U(q)");
                assert!(u >= *p - gas, "{w:?} {share:?} q {q}: {u} < {p} − {gas}");
                let old = bound.u_at(*q).expect("372").0;
                assert!(u <= old + d("0.0000001"), "{w:?} q {q}: {u} выше 372 {old}");
                lower += usize::from(u < old - d("0.01"));
                let hi = pts[(i + 40).min(pts.len() - 1)].0;
                if i % 25 == 0 {
                    let t = up.max(*q, hi, Some(d("0.1"))).expect("верх отрезка");
                    for x in &pts[i..=(i + 40).min(pts.len() - 1)] {
                        assert!(t.u >= x.1 - gas, "{w:?}: отрезок [{q}; {hi}]");
                    }
                }
            }
            let best = pts.iter().map(|x| x.1 - gas).max().unwrap();
            for usd in [d("-1"), d("-0.001"), d("0"), d("0.001"), d("1"), d("5")] {
                for pct in [d("-1"), d("0"), d("0.3")] {
                    let min = (best + usd, pct);
                    let cut = verdict(bound.clone(), &c, gas, min).is_some();
                    let pass = |x: &(Decimal, Decimal, Decimal)| {
                        // % с газом: (прибыль − газ) / вложение; вложение = прибыль / % · 100.
                        let share = x.1 - gas;
                        let base = if x.2.is_zero() { None } else { Some(x.1 / x.2) };
                        share >= min.0 && base.is_none_or(|b| share >= pct * b)
                    };
                    assert!(!(cut && pts.iter().any(pass)), "{w:?} {share:?} {min:?}");
                    let b = bound.best(Some(pct)).unwrap();
                    let old = b.below_usd(min.0) || b.below_pct();
                    assert!(cut || !old, "{w:?}: 372 отсекает, усиленный — нет: {min:?}");
                    more += usize::from(cut && !old);
                    cuts += usize::from(cut);
                }
            }
        }
    }
    println!("точек ниже 372: {lower}; отсечений {cuts}, из них сверх 372: {more}");
    assert!(lower > 0 && more > 0, "газ и доля закрытия ничего не дали");
    assert!(white(&rec.pool), "пул V2 записи — в белом списке");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gas_is_zero_unless_every_source_is_known() {
    let wei = U256::from(1_000_000_000u64);
    let g = |v: &[Option<u64>]| least(v.iter().copied(), wei);
    assert_eq!(g(&[Some(120_000), Some(90_000)]), d("0.00009"));
    assert_eq!(g(&[Some(120_000), None]), Decimal::ZERO);
    assert_eq!(g(&[]), Decimal::ZERO);
    use arb::core::gas_low::low;
    assert_eq!(
        low([Some(d("900")), Some(d("899"))].into_iter()),
        Some(d("899"))
    );
    assert_eq!(low([Some(d("900")), None].into_iter()), None);
    assert_eq!(low([Some(d("0"))].into_iter()), None);
    assert_eq!(low(std::iter::empty()), None);
}
