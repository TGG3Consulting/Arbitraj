//! Файл: tests/dexdex_signals_before_after.rs
//! Что делает: этап 8 (релиз 18.12.2026; К15а, проект 4.1.5, разделы 10 и 14.1; суды С-7-1, С-8-1, С-8-7) — регресс
//! сигналов DEX ↔ DEX живого BSC «до/после» на НАСТОЯЩИХ записях шести пулов BSC двух блоков (routes_2026-10-29 и
//! routes_2026-10-30; route_common). Как живой BSC: биржи есть, вселенная засеяна рынком (решение 572), служба вселенной
//! работает (Universe.running), фоновый граф с НАСТОЯЩИМ владельцем (graph_owner.rs ensure); кошелёк «DEX ↔ DEX» держит
//! только USDT — записанный balanceOf своего узла (executor_v5_bsc_live_2026-11-23/raw_rpc.json), разбор cycle_held.rs:
//! (1) по каждой записи: «до» — прежний путь (cycle_scan.rs scan по рынку; так считает decisions-1203 и релиз, пока
//!     вселенная не готова); «после» — путь, выбранный ботом (cycle_quoting при live → cycle_scan_uni.rs scan): каждый
//!     круг «до» с базой кошелька (USDT) есть «после» с той же базой (суд С-8-1: база режима кошелька — с кошелька);
//! (2) переход блока 10-29 → 10-30 на одном экземпляре (проход по изменениям после снимка владельца) — то же условие;
//! (3) таблица «dexdex_before_after:» прямой записью в stderr (видна в логе CI): круг, базы, чистая прибыль в USD
//!     (прежний — net_profit × курс базы при входе 100 базы; вселенная — usd при верхе входа 100 USD). Строки «до» на
//!     коде decisions-1203 — tests/dexdex_signals_before_1203.rs ветки claude/release-1218-before (журнал этапа 8).
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, universe_link,
//! node::abi, pools::{graph, graph_owner}, quote::{cycle, cycle_cost, cycle_held, cycle_scan, cycle_scan_uni}}.

mod route_common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::abi::IERC20;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{graph, graph_owner};
use arb::venues::bsc_dex::quote::cycle::CycleSignal;
use arb::venues::bsc_dex::quote::{cycle_cost, cycle_held, cycle_scan, cycle_scan_uni};
use arb::venues::bsc_dex::universe_link::live;
use route_common::*;

/// Круг → база → чистая прибыль сигнала в USD (None — не переведена).
type Table = BTreeMap<String, BTreeMap<String, Option<Decimal>>>;

const GAS: u64 = 1_000_000_000;

/// Имя токена или пула записи. Ошибок нет.
fn name(a: Address) -> String {
    let all = [
        (CAKE, "CAKE"), (USDT, "USDT"), (BTCB, "BTCB"), (WBNB, "WBNB"), (CAKE_USDT_PCS, "CAKE-USDT.pcs3"),
        (CAKE_USDT_UNI, "CAKE-USDT.uni3"), (CAKE_WBNB_PCS, "CAKE-WBNB.pcs3"), (WBNB_USDT_V2, "WBNB-USDT.v2"),
        (CAKE_BTCB_UNI, "CAKE-BTCB.uni3"), (BTCB_WBNB_PCS, "BTCB-WBNB.pcs3"),
    ];
    all.iter().find(|(x, _)| *x == a).map_or_else(|| format!("{a:#x}"), |(_, n)| n.to_string())
}

/// Круг сигнала без базы: наименьший поворот «токен -[пул]-> … -> токен». Ошибок нет.
fn circle(s: &CycleSignal) -> String {
    let pool = |r: &PoolRef| if let PoolRef::Contract(a) = r { name(*a) } else { format!("{r:?}") };
    let steps: Vec<(String, String)> = s.hops.iter().map(|h| (name(h.token_in), pool(&h.pool))).collect();
    let n = steps.len();
    let turn = |k: usize| (0..n).map(|j| format!("{} -[{}]-> ", steps[(k + j) % n].0, steps[(k + j) % n].1)).collect::<String>();
    (0..n).map(|k| turn(k) + &steps[k].0).min().unwrap_or_default()
}

/// Монета с нулевыми налогами (итог проверки). Ошибок нет.
fn coin(t: Address, ticker: &str) -> CoinCheck {
    let taxes = CheckState::Known(TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO });
    let asset = Asset { chain: None, ticker: ticker.into(), contract: Some(t) };
    CoinCheck { venue: VenueId("bsc_dex".into()), asset, taxes, source: "запись route_common".into(), checked_at: Some(Utc::now()), wait: None }
}

/// Рынок записи `dir` с настройками циклов (как tests/dexdex_enum.rs market). Ошибок нет.
async fn market(dir: &str) -> Parts {
    let p = parts_from(dir).await;
    let wbnb = format!("{WBNB:#x}");
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!([format!("{USDT:#x}"), wbnb.clone(), format!("{CAKE:#x}")])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(50)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(500)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(wbnb)),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        p.checks.set_coin(coin(t, n));
    }
    p.ctx.settings.set("size.refine_steps", Scope::Global, Some(json!(20)), "тест").await.unwrap();
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    p
}

/// Прежний путь (рыночный реестр): прибыль в USD — net_profit × курс базы (cycle_cost.rs rates). Ошибок нет.
async fn before(p: &Parts) -> Table {
    let mut q = p.quoting();
    q.plan_gas = Some(U256::from(GAS));
    let mut t = Table::new();
    for s in cycle_scan::scan(&q, U256::from(GAS)).await.expect("прежний проход") {
        let rate = cycle_cost::rates(&q, s.base).await.expect("курс базы").base_usdt;
        t.entry(circle(&s)).or_default().insert(name(s.base), s.net_profit.map(|v| v * rate));
    }
    t
}

/// Путь, выбранный ботом (cycle_quoting — вселенная); у кошелька — только USDT по записанному balanceOf. Ошибок нет.
async fn after(p: &Parts) -> Table {
    let rec: Vec<Value> = serde_json::from_str(&std::fs::read_to_string("tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json").unwrap()).unwrap();
    let usdt_live = "0x55d398326f99059ff775485246999027b3197955";
    let full = rec
        .iter()
        .filter(|e| e["method"] == "eth_call" && e["params"][0]["to"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(usdt_live)))
        .filter_map(|e| e["result"].as_str().filter(|r| r.len() == 66 && e["params"][0]["input"].as_str().is_some_and(|i| i.starts_with("0x70a08231"))))
        .map(|r| IERC20::balanceOfCall::abi_decode_returns(&Bytes::from_str(r).unwrap()).expect("balanceOf по ABI"))
        .max()
        .expect("записи balanceOf USDT");
    let u = p.universe();
    let mut q = p.cycle_quoting();
    q.plan_gas = Some(U256::from(GAS));
    let block = q.heads.latest().map_or(0, |x| x.number);
    u.scan.lock().await.held = Some((block, Ok(Some(cycle_held::held_from([(USDT, full), (WBNB, U256::ZERO), (CAKE, U256::ZERO)])))));
    assert!(live(&p.ctx, &u) && q.reg.peer().is_some(), "вселенная готова и снимок есть, а котировка циклов прежняя");
    let mut t = Table::new();
    for s in cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной") {
        t.entry(circle(&s.sig)).or_default().insert(name(s.sig.base), s.usd);
    }
    t
}

/// Ждать снимок владельца, где все пулы рынка не старше их поколения в рыночном реестре. Ошибок нет (паника — 10 с).
async fn caught_up(p: &Parts) {
    let bg = p.universe().reg.graph_cache().bg().clone();
    for _ in 0..1000 {
        if let Some(s) = bg.load() {
            let g = &s.graph;
            let fresh = |r: &PoolRef, n: u64| (0..g.len()).any(|i| g.edge(i).entry.pool.reference == *r && g.edge(i).entry.state_gen >= n);
            if p.registry.snapshot().iter().all(|e| fresh(&e.pool.reference, e.state_gen)) && !bg.catching_up() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("владелец графа вселенной не догнал рынок за 10 с");
}

/// Печать таблицы и проверка: круг «до» с базой кошелька (USDT) есть «после» с той же базой. Ошибок нет (паника — тест).
fn compare(tag: &str, b: &Table, a: &Table) {
    let mut err = std::io::stderr();
    let show = |t: &Table, c: &String| {
        t.get(c).map_or_else(|| "-".to_string(), |m| m.iter().map(|(k, v)| format!("{k} {:?} USD", v.map(|x| x.round_dp(4)))).collect::<Vec<_>>().join(", "))
    };
    for c in b.keys().chain(a.keys()).collect::<BTreeSet<_>>() {
        let _ = writeln!(err, "dexdex_before_after: {tag} | {c} | прежний: {} | вселенная: {}", show(b, c), show(a, c));
    }
    let lost: Vec<&String> = b.iter().filter(|(c, m)| m.contains_key("USDT") && !a.get(*c).is_some_and(|x| x.contains_key("USDT"))).map(|x| x.0).collect();
    let _ = writeln!(err, "dexdex_before_after: {tag} итог: кругов прежний {} вселенная {}; с базой USDT пропало {}", b.len(), a.len(), lost.len());
    assert!(b.values().any(|m| m.contains_key("USDT")), "{tag}: у прежнего пути нет сигналов с базой USDT — сравнивать нечего");
    assert!(lost.is_empty(), "{tag}: сигналы DEX ↔ DEX по вселенной беднее, пропали: {lost:?}");
    stage2::check(tag, a); // Решение 579, этап 3 (Т8-регресс): не беднее этапа 2 — route_common/stage2.rs.
}

/// Служба вселенной работает, фоновый граф и владелец графа вселенной, снимок готов. Возвращает: приёмник событий
/// владельца (держать до конца теста). Ошибок нет (паника — тест).
async fn universe_on(p: &Parts) -> tokio::sync::mpsc::Receiver<arb::gateway::events::MarketEvent> {
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p.ctx.settings.set("dex.graph_background", Scope::Venue("bsc_dex".into()), Some(json!(true)), "тест").await.unwrap();
    let u = p.universe();
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    graph_owner::ensure(&p.ctx, &u.reg, &u.tokens, tx);
    u.running.store(true, Ordering::Release); // суд С-8-4: как после начала сеанса службы
    caught_up(p).await;
    rx
}

#[tokio::test]
async fn live_bsc_signals_not_poorer_before_after() {
    for (tag, dir) in [("10-29", "tests/data/routes_2026-10-29"), ("10-30", "tests/data/routes_2026-10-30")] {
        let p = market(dir).await;
        let b = before(&p).await;
        let _rx = universe_on(&p).await;
        compare(tag, &b, &after(&p).await);
    }
    // (2) переход блока 10-29 → 10-30 на одном экземпляре.
    let p = market("tests/data/routes_2026-10-29").await;
    let _rx = universe_on(&p).await;
    let _ = after(&p).await;
    // Записанные состояния 10-30 тех же шести пулов (entries того же разбора, что у parts_from).
    let next = parts_from("tests/data/routes_2026-10-30").await;
    next.registry.snapshot().into_iter().for_each(|e| p.registry.put((*e).clone()));
    let b = before(&p).await;
    // Первый проход после изменения — снимок старше (изменения отложены), владелец узнаёт о них; второй — по новому снимку.
    let _ = after(&p).await;
    caught_up(&p).await;
    compare("10-29→10-30", &b, &after(&p).await);
}
