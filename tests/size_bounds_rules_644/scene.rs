//! Файл: tests/size_bounds_rules_644/scene.rs
//! Что делает: ядро, снимки стаканов, контекст, источник и параметры подбора для сверки границ (решение 644).
//! Кто вызывает: tests/size_bounds_rules_644.rs. От чего зависит: tests/{size_common, sieve_common}.

use std::sync::Arc;

use arb::core::Core;
use arb::core::costs::Live;
use arb::core::dirctx::DirCtx;
use arb::core::frozen::Frozen;
use arb::core::size::Params;
use arb::core::size_scan::regions;
use arb::core::types::Side;
use chrono::Utc;
use rust_decimal::Decimal;

use crate::cost_recording::{Gas, Priced};
use crate::pair::Sum;
use crate::sieve_common::{self, Src, Way};
use crate::size_common::{Rec, curve::Dir, d, params};

pub async fn core(name: &str) -> Core {
    let dir = std::env::temp_dir().join(format!("arb_644_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sieve_common::core(&dir).await
}

pub fn books(rec: &Rec) -> Frozen {
    Frozen {
        a: arb::core::ask::View::over(Arc::new(sieve_common::frozen(rec, Side::Buy))),
        b: arb::core::ask::View::over(Arc::new(sieve_common::frozen(rec, Side::Sell))),
        at: Utc::now(),
        decided: None,
    }
}

/// Контекст с возвратом USDT в каждой сделке: у биржи B свой минимум вывода.
pub fn context(rec: &Rec, w: Way) -> DirCtx {
    let mut cx = sieve_common::cx(rec, w, d("0.0000283677823166848681016142"), d("2"));
    cx.return_per_trade = true;
    cx.usdt_b = Some(sieve_common::usdt_net());
    cx
}

pub fn priced<'a>(
    core: &'a Core,
    src: &'a Frozen,
    rec: &'a Rec,
    gas: &'a Gas,
    w: Way,
) -> Priced<'a> {
    Priced {
        buy_quotes: Default::default(),
        sell_quotes: Default::default(),
        source: Src {
            live: Live {
                core,
                src: Some(src),
            },
            rec,
            dex_a: w == Way::DexCex,
            dex_b: w == Way::CexDex,
        },
        gas,
        dex_slippage_pct: d("0.5"),
    }
}

/// Параметры живого бота 24.12 (бисекция, пробы, пачка, допуск) и пороги.
pub fn live(rec: &Rec, dir: Dir, budget: Decimal, (steps, probes): (u32, u32)) -> Params {
    let mut p = params(rec, dir, budget);
    (p.bisect_steps, p.bisect_probes) = (steps, probes);
    p.par_points = if probes > 1 { 4 } else { 1 };
    p.tolerance_pct = Decimal::ONE;
    p.ext.no_formula = true;
    p.ext.budget_monotone = matches!(dir, Dir::BingxToDex);
    if matches!(dir, Dir::DexToBingx) {
        p.ext.sell_regions = regions(&rec.bids, Some(&rec.pair));
    }
    (p.ext.min_usd, p.ext.min_pct) = (Some(d("0.001")), Some(d("0.00001")));
    p
}

/// Котировок стало не больше `pct` % прежних.
pub fn fewer(sum: &Sum, pct: u32, name: &str) {
    println!("{name}: подборов {}, котировок DEX {:?}", sum.runs, sum.dex);
    assert!(
        sum.dex[1] * 100 <= sum.dex[0] * pct,
        "{name}: {:?}",
        sum.dex
    );
}
