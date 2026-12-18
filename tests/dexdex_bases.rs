//! Файл: tests/dexdex_bases.rs
//! Что делает: суд С-8-1 (review-8 релиза DEX ↔ DEX) на НАСТОЯЩИХ записях шести пулов BSC (tests/data/routes_2026-10-29,
//! route_common; экземпляр с биржами, вселенная засеяна рыночным реестром):
//! (1) Б1 — режим кошелька: база ∈ dex_dex.base_tokens И есть хотя бы у одного кошелька «DEX ↔ DEX». Балансы кошелька —
//!     записанные ответы balanceOf своего узла BSC (tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json: USDT
//!     кошелька 1 000 и нулевой ответ), разобранные тем же разбором, что у чтения плана (node/abi IERC20 →
//!     quote/cycle_held.rs held_from), положены в память прохода на блок прохода (как кладёт чтение раз на блок):
//!     кошелёк только с USDT → у всех сигналов режима кошелька база USDT (без проверки вселенная выбрала бы WBNB);
//! (2) Б1, информационно — чистая прибыль в USD-монете сети лучшего сигнала круга у прежнего пути и пути вселенной при
//!     ОДИНАКОВОМ верхе входа 100 USD (прежний — dex_dex.probe_input_base = 100 / курс базы, вселенная —
//!     money.max_per_trade_usd = 100): строки «dexdex_profit:» в stderr (видны в логе CI); суды С-8-2 (Н-5), С-8-5
//!     (П2-7) — есть сигнал у прежнего пути — есть и у вселенной, и не ниже;
//! (3) Н1 — тикер токена вселенной из symbol(): записанный ответ symbol() WBNB (tests/data/fstswap_weth_2026-11-14 —
//!     «WBNB») разобран pools/universe_meta.rs take → база WBNB сигнала — «WBNB»; ответа нет — короткий адрес;
//! (4) регресс (judge.md, этап 2г): для пулов рынка ноги, форма и шаги сделки цикла одинаковы при Ctx::universe = нет
//!     (рыночная котировка) и да (котировка вселенной, trade_ctx).
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, pools::{graph, universe_meta}, quote::{cycle,
//! cycle_cost, cycle_held, cycle_rank, cycle_rate, cycle_scan, cycle_scan_uni}, exec::{cycle_gate, cycle_steps},
//! node::abi}.

mod route_common;

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::str::FromStr;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Asset, CheckState, CoinCheck, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::{cycle_gate, cycle_steps};
use arb::venues::bsc_dex::node::abi::IERC20;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{graph, universe_meta};
use arb::venues::bsc_dex::quote::cycle_scan_uni::UniSignal;
use arb::venues::bsc_dex::quote::{Quoting, cycle, cycle_cost, cycle_held, cycle_rank, cycle_rate, cycle_scan, cycle_scan_uni};
use route_common::*;

const GAS: u64 = 1_000_000_000;
const RAW_RPC: &str = "tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json";

/// Монета с нулевыми налогами. Ошибок нет.
fn coin(t: Address, ticker: &str) -> CoinCheck {
    CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: Asset { chain: None, ticker: ticker.into(), contract: Some(t) },
        taxes: CheckState::Known(TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO }),
        source: "проверка налогов (запись route_common)".into(),
        checked_at: Some(Utc::now()),
        wait: None,
    }
}

/// Рынок записи с настройками циклов (базы `bases`, верхи входа). Ошибок нет.
async fn market(bases: &[Address], probe: Decimal) -> Parts {
    let p = parts().await;
    let list: Vec<String> = bases.iter().map(|b| format!("{b:#x}")).collect();
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!(list)),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(50)),
        ("dex_dex.probe_input_base", json!(probe.to_string())),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(1000)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        p.checks.set_coin(coin(t, n));
    }
    p.ctx.settings.set("size.refine_steps", Scope::Global, Some(json!(20)), "тест").await.unwrap();
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p
}

/// Проход вселенной (память прохода — `held` баз кошельков на блок прохода, если задано). Ошибок нет (паника — тест).
async fn uni(p: &Parts, held: Option<Vec<Address>>) -> Vec<UniSignal> {
    let u = p.universe();
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(U256::from(GAS));
    if let Some(h) = held {
        let block = q.heads.latest().map_or(0, |x| x.number);
        u.scan.lock().await.held = Some((block, Ok(Some(h.into_iter().collect()))));
    }
    cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной")
}

/// Записанные ответы balanceOf кошелька по USDT BSC (raw_rpc своего узла; 32-байтные ответы) — разобраны, как у
/// плана: (наибольший, наименьший). Ошибок нет (паника — записи нет).
fn recorded_balances() -> (U256, U256) {
    let rec: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(RAW_RPC).unwrap()).unwrap();
    let usdt = "0x55d398326f99059ff775485246999027b3197955";
    let got: Vec<U256> = rec
        .iter()
        .filter(|e| e["method"] == "eth_call")
        .filter(|e| e["params"][0]["to"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(usdt)))
        .filter(|e| e["params"][0]["input"].as_str().is_some_and(|i| i.starts_with("0x70a08231")))
        .filter_map(|e| e["result"].as_str().filter(|r| r.len() == 66))
        .map(|r| IERC20::balanceOfCall::abi_decode_returns(&Bytes::from_str(r).unwrap()).expect("ответ balanceOf по ABI"))
        .collect();
    (got.iter().copied().max().expect("записи balanceOf"), got.iter().copied().min().unwrap())
}

#[tokio::test]
async fn wallet_mode_base_held_by_wallet() {
    // Записанные ответы: USDT кошелька 1 000 (0x3635c9adc5dea00000) и нулевой.
    let (full, zero) = recorded_balances();
    assert!(!full.is_zero() && zero.is_zero(), "записи balanceOf не те");
    let held = cycle_held::held_from([(USDT, full), (WBNB, zero), (CAKE, zero)]);
    let p = market(&[USDT, WBNB, CAKE], Decimal::ONE_HUNDRED).await;
    let free = uni(&p, None).await;
    let _ = writeln!(std::io::stderr(), "dexdex_bases: без сверки с кошельком базы {:?}", free.iter().map(|s| s.sig.base).collect::<Vec<_>>());
    let p = market(&[USDT, WBNB, CAKE], Decimal::ONE_HUNDRED).await;
    let got = uni(&p, Some(held.into_iter().collect())).await;
    let wallet: Vec<&UniSignal> = got.iter().filter(|s| s.flash.is_none()).collect();
    assert!(!wallet.is_empty(), "кошелёк с USDT — сигналов режима кошелька нет");
    assert!(wallet.iter().all(|s| s.sig.base == USDT), "база не с кошелька: {:?}", wallet.iter().map(|s| s.sig.base).collect::<Vec<_>>());
}

/// Ключ круга сигнала без базы (поворот к наименьшему шагу). Ошибок нет.
fn circle(s: &cycle::CycleSignal) -> String {
    arb::core::cycle_state::key(&arb::venues::bsc_dex::quote::cycle_view::to_dex_cycle(&VenueId("bsc_dex".into()), s))
}

#[tokio::test]
async fn usd_profit_same_cap_both_paths() {
    type Row = (Option<Option<Decimal>>, Option<Decimal>); // прежний (есть сигнал → чистая), вселенная
    let mut rows: BTreeMap<(String, String), Row> = BTreeMap::new();
    for (b, name) in [(USDT, "USDT"), (CAKE, "CAKE"), (WBNB, "WBNB")] {
        let p0 = market(&[b], Decimal::ONE).await;
        let rate = cycle_cost::rates(&p0.quoting(), b).await.expect("курс базы").base_usdt;
        let p = market(&[b], Decimal::ONE_HUNDRED / rate).await;
        let mut q = p.quoting();
        q.plan_gas = Some(U256::from(GAS));
        for s in cycle_scan::scan(&q, U256::from(GAS)).await.expect("прежний проход") {
            rows.entry((circle(&s), name.into())).or_default().0 = Some(s.net_profit.map(|v| v * rate));
        }
        for s in uni(&p, Some(vec![b])).await.into_iter().filter(|s| s.flash.is_none()) {
            rows.entry((circle(&s.sig), name.into())).or_default().1 = s.usd;
        }
    }
    for ((c, b), (old, new)) in &rows {
        let _ = writeln!(std::io::stderr(), "dexdex_profit: база {b} | {c} | прежний {old:?} | вселенная {new:?} (USD, верх входа 100)");
    }
    assert!(!rows.is_empty(), "ни одного сигнала ни у одного пути");
    // Суды С-8-2 (Н-5), С-8-5 (П2-7): есть сигнал у прежнего пути — есть и у вселенной, и не ниже (допуск — погрешность).
    for ((c, b), (old, new)) in &rows {
        let ok = old.is_none_or(|o| new.is_some_and(|n| o.is_none_or(|o| n >= o - o.abs() * Decimal::new(1, 12))));
        assert!(ok, "база {b}, {c}: у вселенной {new:?} — нет сигнала или ниже прежнего {old:?}");
    }
}

#[tokio::test]
async fn universe_ticker_from_symbol() {
    let rec: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/fstswap_weth_2026-11-14/calls.json").unwrap()).unwrap();
    let raw = Bytes::from_str(rec["symbol()_0x95d89b41"].as_str().unwrap()).unwrap();
    let p = market(&[USDT, WBNB, CAKE], Decimal::ONE_HUNDRED).await;
    let u = p.universe();
    assert!(universe_meta::unnamed(&u.tokens, WBNB), "у WBNB вселенной уже есть тикер — проверять нечего");
    assert_eq!(universe_meta::take(&p.ctx, &u.tokens, (&[], &[WBNB]), &[Ok(raw)]), 1);
    assert_eq!(u.tokens.ticker_of(WBNB).as_deref(), Some("WBNB"));
    // Ответа нет — короткий адрес.
    assert_eq!(universe_meta::ticker(&p.ctx, BTCB, None), arb::core::coin_key::short(&BTCB));
    let got = uni(&p, None).await;
    let w: Vec<&UniSignal> = got.iter().filter(|s| s.sig.base == WBNB).collect();
    assert!(!w.is_empty() && w.iter().all(|s| s.sig.base_ticker == "WBNB"), "тикер базы WBNB не из symbol()");
}

/// Отпечаток ног, формы и шагов сделки цикла на окружении `q`. Ошибок нет (паника — тест).
fn plan_print(q: &Quoting, path: &arb::venues::bsc_dex::quote::route_paths::RoutePath) -> String {
    let dec: HashMap<Address, u8> = [CAKE, USDT, BTCB, WBNB].into_iter().map(|t| (t, 18)).collect();
    let legs = cycle::legs_for_cycle(q, path, 18, &dec).expect("ноги цикла");
    let form = cycle_gate::form(&q.ctx, &legs).map(|f| f.text()).unwrap_or_else(|e| e.message);
    let (steps, out) = cycle_steps::exec_steps(&q.ctx, &legs, Decimal::ONE, Decimal::new(1, 3)).expect("шаги");
    let s: Vec<String> = steps
        .iter()
        .map(|x| format!("{:?} {} {} {} {} {} {}", x.entry.pool.reference, x.order.token_in, x.order.token_out, x.order.amount_in, x.order.min_out, x.from_wallet, x.to_wallet))
        .collect();
    let l: Vec<String> = legs.iter().map(|x| format!("{:?} {} {}", x.entry.pool.reference, x.token_in, x.usable.gas)).collect();
    format!("{form} | {out} | {} | {}", l.join(";"), s.join(";"))
}

#[tokio::test]
async fn cycle_trade_same_with_universe_ctx() {
    let p = market(&[USDT, WBNB, CAKE], Decimal::ONE_HUNDRED).await;
    let qm = p.quoting();
    let qu = p.quoting_of(&p.universe(), false);
    assert!(!qm.ctx.universe && qu.ctx.universe, "окружения не те");
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let mut rates = cycle_rate::Rates::new(&g, p.registry.depth());
    let mut n = 0;
    for path in cycle_rank::top(&p.ctx, &g, &mut rates, USDT, 4, 50, None).paths {
        assert_eq!(plan_print(&qm, &path), plan_print(&qu, &path), "сделка цикла по пулам рынка зависит от Ctx::universe");
        n += 1;
    }
    assert!(n > 0, "кругов рынка нет — сравнивать нечего");
}
