//! Файл: tests/dexdex_signals_before_after.rs
//! Что делает: этап 8 (релиз 18.12.2026; К15а, проект 4.1.5, разделы 10 и 14.1, суд С-7-1) — регресс сигналов
//! DEX ↔ DEX живого BSC «до/после» на НАСТОЯЩИХ записях шести пулов BSC двух блоков (tests/data/routes_2026-10-29 и
//! routes_2026-10-30; route_common: CAKE-USDT ×2, CAKE-WBNB, WBNB-USDT V2, CAKE-BTCB, BTCB-WBNB). Экземпляр с биржами,
//! как живой BSC: рыночный реестр, вселенная засеяна им (решение 572), фоновый граф вселенной с НАСТОЯЩИМ владельцем
//! (pools/graph_owner.rs ensure), dex.graph_background = да:
//! (1) по каждой записи: «до» — прежний путь (quote/cycle_scan.rs scan по рыночному реестру; так бот считает и на
//!     decisions-1203, и на релизе, пока вселенная не готова — universe_ready.rs); «после» — путь, который бот
//!     выбирает сам (universe_link.rs cycle_quoting при live → quote/cycle_scan_uni.rs scan, как venue_scan.rs): каждый
//!     круг «до» есть «после» (круг — пулы и направление; база в круг не входит — канонический ключ, И8);
//! (2) переход блока: вселенная посчитана на 10-29, рынок получил записанные состояния 10-30 тех же пулов — проход
//!     вселенной по изменениям (после снимка владельца) ⊇ прежнего пути на том же состоянии рынка;
//! (3) таблица кругов — строки «dexdex_before_after:» прямой записью в stderr (видна в логе CI без --nocapture).
//!     Сумм прибыли нет — только круг и базы. Те же строки «до» на коде decisions-1203 печатает
//!     tests/dexdex_signals_before_1203.rs ветки claude/release-1218-before — сверка в журнале этапа 8.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, universe_link, pools::{graph, graph_owner},
//! quote::{cycle, cycle_scan, cycle_scan_uni}}.

mod route_common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{graph, graph_owner};
use arb::venues::bsc_dex::quote::cycle::CycleSignal;
use arb::venues::bsc_dex::quote::{cycle_scan, cycle_scan_uni};
use arb::venues::bsc_dex::universe_link::live;
use route_common::*;

/// Круг → базы его сигналов.
type Table = BTreeMap<String, BTreeSet<String>>;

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

/// Сигналы → таблица кругов. Ошибок нет.
fn table(sigs: Vec<&CycleSignal>) -> Table {
    let mut t = Table::new();
    for s in sigs {
        t.entry(circle(s)).or_default().insert(s.base_ticker.clone());
    }
    t
}

/// Монета с нулевыми налогами (итог проверки). Ошибок нет.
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
        ("dex_dex.max_cycles_memory", json!(1000)),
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

/// Прежний путь (рыночный реестр). Ошибок нет (паника — тест).
async fn before(p: &Parts) -> Table {
    let mut q = p.quoting();
    q.plan_gas = Some(U256::from(GAS));
    table(cycle_scan::scan(&q, U256::from(GAS)).await.expect("прежний проход").iter().collect())
}

/// Путь, выбранный ботом (cycle_quoting); должен быть вселенной. Ошибок нет (паника — тест).
async fn after(p: &Parts) -> Table {
    let u = p.universe();
    let mut q = p.cycle_quoting();
    assert!(live(&p.ctx, &u) && q.reg.peer().is_some(), "вселенная готова и снимок есть, а котировка циклов прежняя");
    q.plan_gas = Some(U256::from(GAS));
    let got = cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
    table(got.iter().map(|s| &s.sig).collect())
}

/// Ждать снимок владельца, где все пулы рынка не старше их поколения в рыночном реестре. Ошибок нет (паника — 10 с).
async fn caught_up(p: &Parts) {
    let bg = p.universe().reg.graph_cache().bg().clone();
    for _ in 0..1000 {
        if let Some(s) = bg.load() {
            let g = &s.graph;
            let fresh = p.registry.snapshot().iter().all(|e| {
                (0..g.len()).any(|i| g.edge(i).entry.pool.reference == e.pool.reference && g.edge(i).entry.state_gen >= e.state_gen)
            });
            if fresh && !bg.catching_up() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("владелец графа вселенной не догнал рынок за 10 с");
}

/// Печать таблицы и проверка «после ⊇ до». Ошибок нет (паника — тест).
fn compare(tag: &str, b: &Table, a: &Table) {
    let mut err = std::io::stderr();
    for c in b.keys().chain(a.keys()).collect::<BTreeSet<_>>() {
        let show = |t: &Table| t.get(c).map_or_else(|| "-".to_string(), |s| s.iter().cloned().collect::<Vec<_>>().join(","));
        let _ = writeln!(err, "dexdex_before_after: {tag} | {c} | прежний: {} | вселенная: {}", show(b), show(a));
    }
    let lost: Vec<&String> = b.keys().filter(|c| !a.contains_key(*c)).collect();
    let _ = writeln!(err, "dexdex_before_after: {tag} итог: прежний {} вселенная {} пропало {}", b.len(), a.len(), lost.len());
    assert!(!b.is_empty(), "{tag}: прежний путь не нашёл сигналов — сравнивать нечего");
    assert!(lost.is_empty(), "{tag}: сигналы DEX ↔ DEX по вселенной беднее, пропали: {lost:?}");
}

/// Включить фоновый граф и владельца графа вселенной, дождаться снимка. Возвращает: приёмник событий владельца (держать
/// до конца теста). Ошибок нет (паника — тест).
async fn universe_on(p: &Parts) -> tokio::sync::mpsc::Receiver<arb::gateway::events::MarketEvent> {
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p.ctx.settings.set("dex.graph_background", Scope::Venue("bsc_dex".into()), Some(json!(true)), "тест").await.unwrap();
    let u = p.universe();
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    graph_owner::ensure(&p.ctx, &u.reg, &u.tokens, tx);
    // Суд С-8-4: служба вселенной работает (как после начала её сеанса).
    u.running.store(true, std::sync::atomic::Ordering::Release);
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
    let got = load("tests/data/routes_2026-10-30");
    for e in [
        v3(&got, "CAKE-USDT pcs_v3", true, 50, 2500, (-3, 3), CAKE_USDT_PCS, CAKE, USDT),
        v3(&got, "CAKE-USDT uni_v3", false, 60, 3000, (-3, 3), CAKE_USDT_UNI, CAKE, USDT),
        v3(&got, "CAKE-WBNB pcs_v3", true, 50, 2500, (-8, -2), CAKE_WBNB_PCS, CAKE, WBNB),
        v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT),
        v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE),
        v3(&got, "BTCB-WBNB pcs_v3", true, 10, 500, (15, 21), BTCB_WBNB_PCS, BTCB, WBNB),
    ] {
        p.registry.put(e);
    }
    let b = before(&p).await;
    // Первый проход после изменения — снимок старше (изменения отложены), владелец узнаёт о них; второй — по новому снимку.
    let _ = after(&p).await;
    caught_up(&p).await;
    compare("10-29→10-30", &b, &after(&p).await);
}
