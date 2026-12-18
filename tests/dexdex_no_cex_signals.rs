//! Файл: tests/dexdex_no_cex_signals.rs
//! Что делает: решения 563, 570 (этап 2б DEX ↔ DEX; Б4, С1, С3 проекта) — экземпляр БЕЗ бирж (рыночный реестр и список
//! монет пусты, подписки на рынок нет) на НАСТОЯЩЕЙ записи шести пулов BSC (tests/data/routes_2026-10-29, блок
//! 130521896: CAKE-USDT ×2, CAKE-WBNB, WBNB-USDT V2, CAKE-BTCB, BTCB-WBNB; route_common) — пулы лежат в реестре
//! вселенной, как их положили бы слушатели вселенной, итоги проверок — как их пишут задачи вселенной (сверка с квотером
//! обеих сторон, газ пробы, налоги пула и монет — нулевые, записанные значения route_common):
//! (1) якорь без бирж — закреплённый контракт расчётной монеты (tokens_universe.rs anchor, dex.settlement_contract);
//! (2) граф вселенной непуст и содержит пары «монета–монета» (CAKE-WBNB, CAKE-BTCB, BTCB-WBNB — без USDT);
//! (3) котировка циклов без рынка — на вселенной (universe_link.rs cycle_quoting при своей голове);
//! (4) отбор кругов для проверок (universe_select.rs pick) — пулы и токены кругов через «монета–монета»;
//! (5) сигналы DEX ↔ DEX есть: круги лучшего курса (quote/cycle_rank.rs top) допущены к котировке (select::usable на
//!     итогах вселенной), посчитаны математикой пулов (quote/cycle.rs eval) и собраны в сигналы (build_signal).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, universe_link, tokens_universe, pools::{graph,
//! universe_select}, quote::{cycle, cycle_rank, cycle_rate}}.

mod route_common;

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{graph, universe_select};
use arb::venues::bsc_dex::quote::{cycle, cycle_rank, cycle_rate};
use arb::venues::bsc_dex::tokens_universe;
use route_common::*;

/// Монета с нулевыми налогами (итог проверки налогов вселенной). Ошибок нет.
fn coin(t: Address, ticker: &str) -> CoinCheck {
    CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: Asset { chain: None, ticker: ticker.into(), contract: Some(t) },
        taxes: CheckState::Known(TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO }),
        source: "задачи проверок вселенной (запись route_common)".into(),
        checked_at: Some(Utc::now()),
        wait: None,
    }
}

/// Экземпляр без бирж: пустой рынок, вселенная с записанными пулами и итогами. Ошибок нет.
async fn no_cex() -> Parts {
    let p = Parts::new(ctx().await);
    for (n, v) in [
        ("dex.settlement_contract", json!(format!("{USDT:#x}"))),
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!([format!("{USDT:#x}")])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(20)),
        // Суд С-7-1 (Б1): путь вселенной — только когда она готова считать (universe_ready.rs).
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(1000)),
        ("money.max_per_trade_usd", json!(100)),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    let u = p.universe();
    u.tokens.sync(None, &tokens_universe::anchor(&p.ctx));
    for t in [CAKE, USDT, BTCB, WBNB] {
        u.tokens.remember_decimals(t, 18);
    }
    let got = load("tests/data/routes_2026-10-29");
    let pools = [
        v3(&got, "CAKE-USDT pcs_v3", true, 50, 2500, (-3, 3), CAKE_USDT_PCS, CAKE, USDT),
        v3(&got, "CAKE-USDT uni_v3", false, 60, 3000, (-3, 3), CAKE_USDT_UNI, CAKE, USDT),
        v3(&got, "CAKE-WBNB pcs_v3", true, 50, 2500, (-8, -2), CAKE_WBNB_PCS, CAKE, WBNB),
        v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT),
        v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE),
        v3(&got, "BTCB-WBNB pcs_v3", true, 10, 500, (15, 21), BTCB_WBNB_PCS, BTCB, WBNB),
    ];
    for e in pools {
        let r = e.pool.reference.clone();
        u.reg.put(e);
        u.checks.update_pool(&r, |f| {
            f.gas_buy = Some(120_000);
            f.gas_sell = Some(120_000);
            f.quoter.buy = Some(Ok(()));
            f.quoter.sell = Some(Ok(()));
            f.taxes = Some(clean_taxes());
        });
    }
    for (t, n) in [(CAKE, "CAKE"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        u.checks.set_coin(coin(t, n));
    }
    p
}

#[tokio::test]
async fn no_cex_instance_has_coin_coin_graph_and_signals() {
    let p = no_cex().await;
    let u = p.universe();
    // Без бирж: рыночный реестр и монеты пусты, подписки на рынок нет.
    assert!(p.registry.snapshot().is_empty() && p.tokens.all().is_empty() && p.market_link.get().is_none());
    // (1) якорь без бирж.
    assert_eq!(u.tokens.usdt(&p.ctx).unwrap(), USDT, "якорь вселенной без бирж не найден");
    // (2) граф вселенной непуст, есть «монета–монета».
    let g = graph::build(&p.ctx, &u.reg, &u.tokens, 18).expect("граф вселенной");
    assert!(g.len() >= 6, "граф вселенной пуст: {}", g.len());
    let coin_coin = (0..g.len()).filter(|i| g.edge(*i).a != USDT && g.edge(*i).b != USDT).count();
    assert!(coin_coin >= 3, "в графе вселенной нет пар «монета–монета»: {coin_coin}");
    // (3) котировка циклов без рынка — на вселенной (сеанс со своей головой ставит own).
    assert_eq!(p.cycle_quoting().reg.snapshot().len(), 0, "без сеанса вселенной — рыночная котировка, как раньше");
    u.own.store(true, Ordering::Release);
    // Суд С-8-4: сеанс службы начат — служба работает (universe_session.rs Session::start).
    u.running.store(true, Ordering::Release);
    let q = p.cycle_quoting();
    assert_eq!(q.reg.snapshot().len(), 6, "котировка циклов без бирж не на вселенной");
    // (4) отбор кругов для проверок — пулы кругов, в т.ч. «монета–монета».
    let (sel_pools, sel_tokens) = universe_select::pick(&q).await.expect("отбор кругов вселенной");
    assert!(sel_pools.contains(&arb::core::types::PoolRef::Contract(CAKE_WBNB_PCS)), "{sel_pools:?}");
    assert!(sel_tokens.contains(&WBNB) && sel_tokens.contains(&CAKE));
    // (5) сигналы: лучшие круги базы USDT — ноги, расчёт, сигнал.
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    let mut rates = cycle_rate::Rates::new(&g, u.reg.depth());
    let ranked = cycle_rank::top(&p.ctx, &g, &mut rates, USDT, 4, 20, None);
    assert!(!ranked.paths.is_empty(), "перебор вселенной не нашёл кругов");
    let dec: HashMap<Address, u8> = [CAKE, USDT, BTCB, WBNB].into_iter().map(|t| (t, 18)).collect();
    let mut signals = Vec::new();
    let mut why = Vec::new();
    for path in &ranked.paths {
        let legs = match cycle::legs_for_cycle(&q, path, 18, &dec) {
            Ok(l) => l,
            Err(e) => {
                why.push(e);
                continue;
            }
        };
        let Ok(done) = cycle::eval(&p.ctx, &legs, Decimal::new(100, 0)) else {
            continue;
        };
        let sig = cycle::build_signal(&p.ctx, USDT, "USDT", &done, &legs, U256::from(1_000_000_000u64), Decimal::ZERO, Some(Decimal::new(600, 0)));
        if let Ok(s) = sig {
            signals.push((path.steps.len(), s));
        }
    }
    assert!(!signals.is_empty(), "сигналов DEX ↔ DEX без бирж нет; причины ног: {why:?}");
    // Есть сигнал круга через «монета–монета» (длина ≥ 3: USDT → CAKE → WBNB → USDT и т.п.).
    assert!(signals.iter().any(|(n, _)| *n >= 3), "нет сигнала через пары «монета–монета»");
}
