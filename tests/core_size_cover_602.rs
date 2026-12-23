//! Файл: tests/core_size_cover_602.rs
//! Что проверяет: решение 602 (t159 рев.1, Т3, Т5, Т6) — закрытие отрезка объёмов верхом прибыли (core/size_cover.rs) на
//! записанных данных (tests/sieve_common: стакан BingX CAKE-USDT, пул CAKE/USDT V2; полный расчёт costs.rs) против
//! ПЕРЕБОРА всех шагов отрезка (шаг — 1/300 глубины):
//! - закрыто без проходящего ⇒ перебор проходящих не находит — в том числе когда порог на g/2 ниже лучшей прибыли;
//! - закрыто с найденным ⇒ лучший перебора выше него не больше чем на g;
//! - ни один расчёт не выше верха; расчётов не больше N; при N = 0…8 найденное не хуже начального объёма;
//! - место нужно другим (free = нет) — ни одного расчёта.
//!
//! Газ, доля закрытия, пороги — сценарий. Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_cover, size_upper, costs}, quote/bound_dual.rs, tests/sieve_common.

mod sieve_common;
mod size_common;

use std::sync::Arc;

use arb::core::costs::{self, Live};
use arb::core::dirctx::DirCtx;
use arb::core::frozen::Frozen;
use arb::core::size_cover::{Cover, Goal, Ground, Run};
use arb::core::size_upper::{Line, Upper};
use arb::core::types::Side;
use arb::venues::bsc_dex::quote::bound_dual::{Net, PoolIn};
use rust_decimal::Decimal;
use sieve_common::{Books, Src, Way, covers, cx, frozen};
use size_common::{CAKE, Rec, USDT, d};

/// Снимок записи: полный расчёт и касательные пула V2.
struct Scene<'a> {
    cx: &'a DirCtx,
    src: Src<'a>,
    net: Option<Net>,
    gas: Decimal,
    free: bool,
    evals: u32,
}

#[async_trait::async_trait]
impl Ground for Scene<'_> {
    async fn point(&mut self, q: Decimal) -> Result<Option<(Decimal, Decimal)>, String> {
        self.evals += 1;
        Ok(calc(self.cx, &self.src, self.gas, q).await)
    }

    async fn tangent(
        &mut self,
        x: Decimal,
        k: Decimal,
        want: Decimal,
    ) -> Result<Option<Line>, String> {
        let Some(net) = &self.net else {
            return Ok(None);
        };
        let t = net.line(&self.src.rec.ctx, x, k, want, d("0.0001"))?;
        Ok(Some(Line {
            slope: t.slope,
            add: t.add,
        }))
    }

    fn free(&self) -> bool {
        self.free
    }
}

/// Полный расчёт минус газ сценария: (прибыль, %).
async fn calc(cx: &DirCtx, src: &Src<'_>, gas: Decimal, q: Decimal) -> Option<(Decimal, Decimal)> {
    let c = costs::evaluate_with(cx, q, src).await.ok()?;
    let p = c.profit_usd - gas;
    Some((p, p / c.invested * Decimal::ONE_HUNDRED))
}

/// Сколько случаев и сколько из них закрыто.
#[derive(Default)]
struct Seen {
    cases: usize,
    closed: usize,
    none: usize,
    near: usize,
    lines: u32,
}

#[tokio::test]
async fn closed_means_nothing_better() {
    let dir = std::env::temp_dir().join(format!("arb_cover_602_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = sieve_common::core(&dir).await;
    let rec = Rec::load("cover-602").await;
    let fz = Frozen {
        a: Arc::new(frozen(&rec, Side::Buy)),
        b: Arc::new(frozen(&rec, Side::Sell)),
        at: chrono::Utc::now(),
        decided: None,
    };
    let depth: Decimal = rec.asks.iter().map(|l| l.qty).sum();
    let step = (depth / Decimal::from(300) / rec.pair.step_size).floor() * rec.pair.step_size;
    let mut seen = Seen::default();
    for w in [Way::CexDex, Way::DexCex, Way::CexCex] {
        for share in [None, Some(d("0.39"))] {
            let mut c = cx(&rec, w, d("0.0005"), d("1"));
            c.closure_share = share;
            let gas = if w == Way::CexCex { d("0") } else { d("0.3") };
            let books = Books {
                a: frozen(&rec, Side::Buy),
                b: frozen(&rec, Side::Sell),
            };
            let (bound, _) = Box::pin(covers(&core, &rec, w, &c, &books, None)).await;
            let new = |free| Scene {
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
                net: net(&rec, w, gas),
                gas,
                free,
                evals: 0,
            };
            // Перебор.
            let mut all = Vec::new();
            let base = new(true);
            for n in 1..=300u64 {
                let q = Decimal::from(n) * step;
                all.push(calc(&c, &base.src, gas, q).await.map(|x| (n, x.0, x.1)));
            }
            let ok: Vec<_> = all.into_iter().flatten().collect();
            assert!(ok.len() > 20, "{w:?}: допустимых мало {}", ok.len());
            let (lo, hi) = (ok[0].0, ok[ok.len() - 1].0);
            let best = ok.iter().map(|x| x.1).max().unwrap();
            for gap in [d("0.02"), d("0.05"), d("0.5")] {
                for (min_usd, min_pct) in [
                    (best - gap / Decimal::TWO, d("-100")),
                    (best - Decimal::ONE, d("-100")),
                    (best + d("0.001"), d("-100")),
                    (best + Decimal::ONE, d("0")),
                    (best - Decimal::TEN, ok[ok.len() / 2].2),
                ] {
                    let pass = |x: &&(u64, Decimal, Decimal)| x.1 >= min_usd && x.2 >= min_pct;
                    let top = ok.iter().filter(pass).map(|x| x.1).max();
                    for (extra, start) in [(0, None), (3, Some(hi)), (8, Some(lo)), (300, None)] {
                        let goal = Goal {
                            min_usd,
                            min_pct,
                            gap,
                            extra,
                        };
                        let mut g = new(true);
                        let mut up = Upper::new(bound.clone(), &c, gas).expect("верх");
                        let r = Run::new(&mut g, &mut up, step, goal)
                            .cover((lo, hi), start, false)
                            .await;
                        check(&r, top, &goal, &mut seen);
                        assert_eq!(r.evals, g.evals);
                        seen.near += usize::from(min_usd == best - gap / Decimal::TWO);
                    }
                    let mut g = new(false);
                    let mut up = Upper::new(bound.clone(), &c, gas).expect("верх");
                    let goal = Goal {
                        min_usd,
                        min_pct,
                        gap,
                        extra: 8,
                    };
                    let r = Run::new(&mut g, &mut up, step, goal)
                        .cover((lo, hi), Some(hi), true)
                        .await;
                    assert_eq!(
                        (r.evals, g.evals),
                        (0, 0),
                        "место нужно другим, а расчёт пошёл"
                    );
                }
            }
        }
    }
    println!(
        "случаев {}, закрыто {}, из них без проходящих {}, порог у лучшей {}, касательных {}",
        seen.cases, seen.closed, seen.none, seen.near, seen.lines
    );
    assert!(seen.closed > seen.cases / 2 && seen.none > 0 && seen.near > 0 && seen.lines > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Итог закрытия против перебора: `top` — лучшая проходящая прибыль перебора.
fn check(r: &Cover, top: Option<Decimal>, goal: &Goal, seen: &mut Seen) {
    assert!(r.broken.is_none(), "расчёт выше верха: {:?}", r.broken);
    assert!(
        r.evals <= goal.extra,
        "расчётов {} > {}",
        r.evals,
        goal.extra
    );
    seen.cases += 1;
    seen.lines += r.lines;
    if let Some((_, p)) = r.star {
        assert!(
            p >= goal.min_usd && top.is_some_and(|t| p <= t),
            "найденный не из перебора"
        );
    }
    if r.stop.is_some() {
        return;
    }
    seen.closed += 1;
    assert_eq!(r.left, Decimal::ZERO);
    match (top, r.star) {
        (Some(t), Some((_, p))) => assert!(t <= p + goal.gap, "лучше на {} > g", t - p),
        (Some(t), None) => panic!("закрыто «нет проходящих», а перебор нашёл {t} при {goal:?}"),
        (None, _) => seen.none += 1,
    }
}

/// Пул V2 записи как сторона DEX направления; биржа ↔ биржа — None.
fn net(rec: &Rec, w: Way, gas: Decimal) -> Option<Net> {
    let sell = match w {
        Way::CexDex => true,
        Way::DexCex => false,
        Way::CexCex => return None,
    };
    let rho = sieve_common::dex_bound(rec, sell).rho;
    Some(Net {
        sell,
        coin: (CAKE, 18),
        cash: (USDT, 18),
        direct: vec![PoolIn {
            entry: rec.pool.clone(),
            gas,
        }],
        mids: vec![],
        price: if sell { rho } else { Decimal::ONE / rho },
    })
}
