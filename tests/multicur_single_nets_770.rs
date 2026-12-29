//! Файл: tests/multicur_single_nets_770.rs
//! Что делает: решение 770, пакет П4.1 — у бота без списка валют расчёт, план, границы ордера, сигнал и его ряд σ байт в байт те же, что у
//! прежней сборки (9d8945244): снимки tests/data/multicur_770/single/net_*.txt сняты этим же тестом на ней.
//! - bsc — записанные стакан BingX и пул PancakeSwap CAKE, газ из записи, D = USDT;
//! - ethereum — записанные пулы кандидатов Т11, стакан CAKE, приведённый к цене монеты, D = USDT;
//! - base — та же запись CAKE с валютой сети USDC: записи стакана биржи к USDC в сети Base нет;
//! - signal — проход монеты на стенде: цены, спред, объём, причина, ряд σ.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{size,sieve,cands,upper,route,multicur_guard}_common, arb::core.

mod cands_common;
#[path = "size_common/cost_recording.rs"]
mod cost_recording;
mod deod_661_common;
#[path = "size_bounds_rules_644/eth.rs"]
mod eth;
mod exec_range_common;
mod multicur_guard_common;
mod route_common;
mod sieve_common;
mod size_common;
mod upper_common;

use arb::core::costs::{self, Calc, Live, Source};
use arb::core::dirctx::DirCtx;
use arb::core::frozen::Frozen;
use arb::core::size::Fail;
use arb::core::types::{ChainId, Side};
use cost_recording::{Priced, recording};
use exec_range_common::alone;
use multicur_guard_common::{desk, same, shim, timeless, way};
use rust_decimal::Decimal;
use sieve_common::{Src, Way};
use size_common::{Rec, d};

const WAYS: [Way; 3] = [Way::CexDex, Way::DexCex, Way::CexCex];
const SIZES: [&str; 6] = ["0.5", "3", "40", "700", "5000", "90000000"];

fn books(rec: &Rec, cur: &str) -> Frozen {
    let side = |s| {
        let mut b = sieve_common::frozen(rec, s);
        if b.fee.asset == "USDT" {
            b.fee.asset = cur.into();
        }
        shim::snap(b)
    };
    Frozen { a: side(Side::Buy), b: side(Side::Sell), at: chrono::Utc::now(), decided: None }
}

/// Контекст: возврат выручки в каждой сделке, валюта и имя сети — свои.
fn context(rec: &Rec, w: Way, cur: &str, chain: Option<&str>) -> DirCtx {
    let mut cx = sieve_common::cx(rec, w, d("0.0000283677823166848681016142"), d("2"));
    cx.return_per_trade = true;
    let mut net = sieve_common::usdt_net();
    net.asset.ticker = cur.into();
    cx.usdt_b = (w != Way::CexDex).then_some(net);
    cx.quote = vec![cur.into(), cur.into()];
    cx.usdt.ticker = cur.into();
    let chain = chain.map(|c| ChainId(c.into()));
    (cx.dir.asset.chain, cx.usdt.chain) = (chain.clone(), chain);
    cx
}

fn shown(r: Result<Calc, Fail>) -> String {
    r.map_or_else(|e| format!("{e:?}"), |c| timeless(&c))
}

/// Все объёмы одного направления: полный расчёт, под бюджетом и остаток сделки.
async fn told<S: Source>(t: &mut Vec<String>, name: &str, cx: &DirCtx, src: &S) {
    for q in SIZES {
        t.push(format!("{name} {q}: {}", shown(costs::evaluate_with(cx, d(q), src).await)));
        for cap in ["20", "100"] {
            let c = costs::evaluate_capped(cx, d(q), src, Some(d(cap))).await;
            let c = c.map(|c| format!("списание {} комиссия {} худшая {}", c.spend_max, c.spend_fee, c.buy_worst));
            t.push(format!("{name} {q} бюджет {cap}: {c:?}"));
        }
        t.push(format!("{name} {q} остаток: {:?}", costs::held_value(cx, d(q), d("2.2"), src).await));
    }
}

async fn core(name: &str) -> arb::core::Core {
    let dir = std::env::temp_dir().join(format!("arb-770-net-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sieve_common::core(&dir).await
}

/// Запись CAKE с валютой сети `cur`.
async fn recorded(name: &str, cur: &str, chain: Option<&str>) -> Vec<String> {
    let (core, (rec, gas)) = (core(name).await, recording().await);
    let (fz, mut t) = (books(&rec, cur), vec![]);
    for w in WAYS {
        let cx = context(&rec, w, cur, chain);
        let live = Live { core: &core, src: Some(&fz) };
        let src = Src { live, rec: &rec, dex_a: w == Way::DexCex, dex_b: w == Way::CexDex };
        let priced = Priced {
            buy_quotes: Default::default(),
            sell_quotes: Default::default(),
            source: src,
            gas: &gas,
            dex_slippage_pct: d("0.5"),
        };
        told(&mut t, &format!("{w:?}"), &cx, &priced).await;
    }
    assert!(t.iter().any(|l| l.contains(cur)));
    t
}

#[test]
fn bsc_is_the_same() {
    alone(async { same("net_bsc", &recorded("bsc", "USDT", None).await) });
}

#[test]
fn base_is_the_same() {
    alone(async { same("net_base", &recorded("base", "USDC", Some("base")).await) });
}

#[test]
fn ethereum_is_the_same() {
    alone(async {
        let (core, mut t) = (core("eth").await, vec![]);
        for path in cands_common::records().into_iter().take(4) {
            let c = cands_common::load(&path).await;
            let price = eth::price(&c).await;
            let (mut rec, gas) = recording().await;
            eth::scale(&mut rec, price);
            let fz = books(&rec, "USDT");
            for w in [Way::CexDex, Way::DexCex] {
                let cx = context(&rec, w, "USDT", Some("ethereum"));
                let live = Live { core: &core, src: Some(&fz) };
                let src = eth::Eth { live, cand: &c, gas: &gas, sells: w == Way::CexDex, memo: Default::default(), asked: Default::default() };
                let name = format!("{} {w:?}", path.file_name().unwrap().to_str().unwrap());
                for usd in ["5", "50", "400"] {
                    let q = (d(usd) / price).round_dp(2);
                    t.push(format!("{name} {q}: {}", shown(costs::evaluate_with(&cx, q, &src).await)));
                }
            }
        }
        same("net_ethereum", &t);
    });
}

/// Проход монеты: строка экрана и ряд σ — с настройкой объёма проверки сигнала и без неё.
#[test]
fn signal_is_the_same() {
    use arb::core::tick_plan::Run;
    alone(async {
        let d1 = desk("net-signal").await;
        let (core, mut t) = (&d1.r.s.core, vec![]);
        let asset = way().asset;
        for probe in [None, Some("0.01"), Some("30")] {
            if let Some(p) = probe {
                d1.r.s.set("signal.probe_usd", None, serde_json::json!(p)).await;
            }
            assert!(d1.known());
            let run = Run { venues: [way().buy_on, way().sell_on].into(), first: Default::default(), pool: None };
            arb::core::evaluate::evaluate(core, &asset, &run, chrono::Utc::now()).await;
            let all = core.inner.spreads.read().unwrap().clone();
            let v = all.get(&way()).expect("строка направления");
            let p = v.prices.as_ref().map(|p| (p.buy, p.sell, p.fees_pct, p.qty, p.venue_sale.is_some()));
            t.push(format!("объём проверки {probe:?}: {p:?} спред {:?} {:?}", v.spread_pct, v.state));
            // Ряд продажи у стенда — до часа вперёд, проход его не меняет; ряд покупки пишет проход, и σ в нём зависит от времени между проходами:
            // сверяется, что он есть.
            let (mut row, soon) = (core.inner.vol.lock().unwrap(), chrono::Utc::now() + chrono::Duration::hours(1));
            let (a, b) = (way().buy_on, way().sell_on);
            let sell: Decimal = row.sigma(&b, &asset, &way().sell_cash, Side::Sell, &a, 600, soon).unwrap();
            let buy = row.sigma(&a, &asset, &way().buy_cash, Side::Buy, &b, 600, soon).is_ok();
            t.push(format!("σ продажи {}, ряд покупки измерен: {buy}", sell.round_dp(9)));
        }
        same("net_signal", &t);
    });
}
