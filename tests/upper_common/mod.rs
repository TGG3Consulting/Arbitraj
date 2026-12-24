//! Файл: tests/upper_common/mod.rs
//! Что делает: сверка прямых верха прибыли стороны DEX (решение 602; venues/bsc_dex/frozen_upper.rs line) с НАСТОЯЩИМИ
//! котировками адаптера (классика, умный режим, граф) на одном наборе пулов: ни одна котировка не лучше ни одной прямой
//! — ни первой (ρ), ни касательных, построенных в других точках; касательная не выше ρ в своей точке.
//! Кто вызывает: tests/bsc_dex_bound_tangent_602.rs, tests/t159_candidates_t11.rs.
//! От чего зависит: arb::venues::bsc_dex::{frozen_upper, quote, parts}.
#![allow(dead_code)]

use alloy_primitives::{Address, U256};
use arb::core::types::{Asset, Quote, Side, TokenTaxes};
use arb::gateway::rate_bound::{UpperAsk, UpperLine, kinds_of};
use arb::venues::bsc_dex::frozen_upper::line;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;
use arb::venues::bsc_dex::quote::{direct_route, graph_route, smart_quote};
use rust_decimal::Decimal;

/// Цена газа котировки, wei (сценарий).
const GAS: u64 = 1_000_000_000;

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

pub fn zero() -> TokenTaxes {
    TokenTaxes {
        buy_pct: Decimal::ZERO,
        sell_pct: Decimal::ZERO,
        transfer_pct: Decimal::ZERO,
    }
}

/// Монета и валюта сети набора: адрес, decimals.
#[derive(Clone, Copy)]
pub struct Pair {
    pub coin: (Address, u8),
    pub cash: (Address, u8),
}

impl Pair {
    pub fn asset(&self) -> Asset {
        Asset {
            chain: None,
            ticker: "CAKE".into(),
            contract: Some(self.coin.0),
        }
    }
}

/// Котировки трёх режимов на объём.
pub async fn quotes(p: &Parts, w: Pair, side: Side, qty: Decimal) -> Vec<Quote> {
    let q = p.quoting();
    let (t, asset) = (zero(), w.asset());
    let dec = |m: Mid| q.tokens.decimals_known(m.address).map(|x| (m, x));
    let mids: Vec<(Mid, u8)> = q.mids.active(&q.ctx).into_iter().filter_map(dec).collect();
    let names = Names {
        usdt: (w.cash.0, "USDT"),
        coin: (w.coin.0, "CAKE"),
        mids: &q.mids,
        gas: "BNB",
    };
    let v = Via {
        q: &q,
        coin: w.coin.0,
        usdt: w.cash.0,
        side,
        taxes: &t,
        coin_dec: w.coin.1,
        usdt_dec: w.cash.1,
    };
    let gas = U256::from(GAS);
    let own = q.reg.by_pair(w.coin.0, w.cash.0);
    let keep = |_: &Entry| true;
    let a = direct_route::quote(&v, &names, &asset, qty, own.clone(), &mids, &keep, gas).await;
    let b = smart_quote::quote(&v, &names, &asset, qty, own, &mids, gas).await;
    let c = graph_route::quote(&v, &names, &asset, qty, gas).await;
    [a, b, c].into_iter().flatten().collect()
}

pub fn ask(at: Option<Decimal>, k: Decimal, want: Decimal) -> UpperAsk {
    UpperAsk {
        at,
        k,
        want,
        tol: d("0.001"),
        ..UpperAsk::first(Decimal::ZERO)
    }
}

/// Значение прямой стороны в x: у первой прямой наклон — курс ρ.
fn value(l: &UpperLine, first: bool, side: Side, k: Decimal, x: Decimal) -> Decimal {
    match (first, side) {
        (false, _) => l.slope * x + l.add,
        (true, Side::Sell) => k * l.slope * x + l.add,
        (true, Side::Buy) => -k * x / l.slope + l.add,
    }
}

/// Итог сверки стороны.
#[derive(Debug, Default)]
pub struct Seen {
    pub quotes: usize,
    /// Касательных теснее ρ на 1 и больше.
    pub better: usize,
    pub kinds: Vec<&'static str>,
    /// Котировки лучше прямой (должно быть пусто).
    pub beaten: Vec<String>,
    /// Прямая не построена: класс причины на каждую попытку (метод не действует).
    pub refused: Vec<&'static str>,
}

/// Сверка стороны на объёмах `sizes` при множителях 1 и 0,61. Паника — касательная выше ρ в своей точке.
pub async fn check_side(p: &Parts, w: Pair, side: Side, sizes: &[Decimal]) -> Seen {
    let (q, asset) = (p.quoting(), w.asset());
    let mut real = Vec::new();
    for x in sizes {
        real.extend(quotes(p, w, side, *x).await.into_iter().map(|r| (*x, r)));
    }
    let mut seen = Seen {
        quotes: real.len(),
        ..Seen::default()
    };
    for k in [Decimal::ONE, d("0.61")] {
        let rho = match line(&q, &asset, side, &ask(None, k, Decimal::ZERO)) {
            Ok(l) => l,
            Err((class, _)) => {
                seen.refused.push(class);
                continue;
            }
        };
        seen.kinds = kinds_of(&rho.pools);
        let mut lines = vec![(rho.clone(), true)];
        let sign = if side == Side::Sell { k } else { -k };
        for x in sizes {
            let b = value(&rho, true, side, k, *x);
            let here = real.iter().filter(|r| r.0 == *x);
            let best = here
                .map(|(x, r)| sign * r.avg_price * *x)
                .max()
                .unwrap_or(b);
            // Нужное — на полпути от ρ к лучшей котировке: достижимо касательной на больших объёмах.
            let want = (b + best) / Decimal::TWO;
            let l = match line(&q, &asset, side, &ask(Some(*x), k, want)) {
                Ok(l) => l,
                Err((class, _)) => {
                    seen.refused.push(class);
                    continue;
                }
            };
            let a = value(&l, false, side, k, *x);
            assert!(
                a <= b + d("0.000001"),
                "{side:?} {x}: касательная {a} выше ρ {b}"
            );
            seen.better += usize::from(b - a > Decimal::ONE);
            lines.push((l, false));
        }
        for (x, r) in &real {
            let got = sign * r.avg_price * *x;
            for (l, first) in &lines {
                let top = value(l, *first, side, k, *x);
                if got > top + d("0.0000001") {
                    seen.beaten
                        .push(format!("{side:?} {x} ×{k}: {got} выше {top}"));
                }
            }
        }
    }
    seen
}
