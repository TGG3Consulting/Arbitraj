//! Файл: tests/dexdex_enum.rs
//! Что делает: решения 564, 565 (этап 5 DEX ↔ DEX, 4.3 и 14.1 проекта; К14, Б2, Б6, В1, Г3, З1) — перебор кругов по
//! вселенной на НАСТОЯЩЕЙ записи шести пулов BSC (tests/data/routes_2026-10-29, блок 130521896; route_common: CAKE-USDT
//! ×2, CAKE-WBNB, WBNB-USDT V2, CAKE-BTCB, BTCB-WBNB):
//! (1) полнота: перебор «лучшим первым» через все рёбра (cycle_enum.rs) находит каждый круг прежнего перебора
//!     (cycle_rank.rs top по каждой базе), кроме отсечённых строгим верхом ρ < 1 (тот же отсев, решение 373), — по
//!     каноническому ключу без базы; повторов нет;
//! (2) хаб-ребро: изменился только пул WBNB-USDT V2 — находятся ровно круги через него (WBNB → … → USDT → WBNB и др.);
//! (3) пределы (Г3): предел ветвей 1 — отрезанное считается (cut, cut_pools); срок истёк — необработанные рёбра
//!     возвращаются (идут в следующий проход), не теряются;
//! (4) регресс «до/после» (З1, К15а): экземпляр с биржами — сигналы прохода по вселенной, засеянной рынком
//!     (cycle_scan_uni.rs), не беднее сигналов прежнего прохода по рынку (cycle_scan.rs scan): каждый ключ прежних есть;
//! (5) ждущий круг (Б6): налоги BTCB не проверены — круги через BTCB ждут (cycle_wait.rs, предмет — в отборе проверок);
//!     итог проверки налогов (новое поколение итогов) — тот же круг считается в следующем проходе без изменения пулов;
//! (6) замер этапа 5 (кругов на изменённый пул, мс прохода, раскрытых ветвей) — строка «dexdex_enum замер:» в stderr.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, pools::graph, quote::{cycle_enum, cycle_bound,
//! cycle_rate, cycle_rank, cycle_scan, cycle_scan_uni, cycle_view}}, arb::core::cycle_state.

mod route_common;

use std::collections::HashSet;
use std::io::Write;
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::quote::cycle_enum::{self, Limits};
use arb::venues::bsc_dex::quote::{cycle_bound, cycle_rank, cycle_rate, cycle_scan, cycle_scan_uni, cycle_tally, cycle_view};
use route_common::*;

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

/// Рынок из записи с настройками циклов. Принимает: проверять ли налоги BTCB. Ошибок нет.
async fn market(btcb: bool) -> Parts {
    let p = parts().await;
    let wbnb = format!("{WBNB:#x}");
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!([format!("{USDT:#x}"), wbnb.clone(), format!("{CAKE:#x}")])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(50)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(wbnb)),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB")] {
        p.checks.set_coin(coin(t, n));
    }
    if btcb {
        p.checks.set_coin(coin(BTCB, "BTCB"));
    }
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    p
}

/// Ключи кругов прежнего перебора по всем базам графа. Ошибок нет.
fn old_keys(p: &Parts, g: &graph::Graph) -> HashSet<Vec<u8>> {
    let mut rates = cycle_rate::Rates::new(g, p.registry.depth());
    let mut out = HashSet::new();
    for base in [USDT, WBNB, CAKE, BTCB] {
        for path in cycle_rank::top(&p.ctx, g, &mut rates, base, 4, 1000, None).paths {
            let hops: Vec<(usize, Address)> = path
                .steps
                .iter()
                .map(|s| ((0..g.len()).find(|&i| g.edge(i).entry.pool.reference == s.edge.entry.pool.reference).unwrap(), s.token_in))
                .collect();
            // Отсечённые строгим верхом (ρ < 1) прежний проход тоже не считал (решение 373) — их не сравниваем.
            let mut b = cycle_bound::Bounds::new(g);
            let rho = hops.iter().fold(1.0, |acc, &(i, t)| cycle_bound::mul_up(acc, b.edge(&p.ctx, g, i, t)));
            if rho >= 1.0 {
                out.insert(cycle_enum::canon(g, &hops));
            }
        }
    }
    out
}

#[tokio::test]
async fn enum_is_complete_hub_edge_and_limits() {
    let p = market(true).await;
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф");
    let all: Vec<usize> = (0..g.len()).collect();
    let mut rates = cycle_rate::Rates::new(&g, p.registry.depth());
    let mut bounds = cycle_bound::Bounds::new(&g);
    let lim = Limits { max_len: 4, branches: 100_000, deadline: Instant::now() + Duration::from_secs(60) };
    let t0 = Instant::now();
    let (found, st, left) = cycle_enum::run(&p.ctx, &g, (&mut rates, &mut bounds), &all, &lim);
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(left.is_empty() && !st.timed_out && st.cut == 0);
    let keys: HashSet<Vec<u8>> = found.iter().map(|f| f.key.clone()).collect();
    assert_eq!(keys.len(), found.len(), "повторы кругов");
    let old = old_keys(&p, &g);
    assert!(!old.is_empty(), "прежний перебор кругов не нашёл");
    assert!(old.is_subset(&keys), "перебор вселенной потерял круги прежнего: {} из {}", old.difference(&keys).count(), old.len());
    let _ = writeln!(
        std::io::stderr(),
        "dexdex_enum замер: рёбер {} изменённых {} кругов {} (на ребро наибольшее {}, в среднем {:.2}) раскрыто ветвей {} отсечено верхом {} мс {:.3}",
        g.len(), st.starts, st.found, st.max_per_pool, st.found as f64 / st.starts.max(1) as f64, st.expanded, st.pruned, ms
    );
    // (2) хаб-ребро WBNB-USDT V2: ровно круги через него.
    let hub: Vec<usize> = all.iter().copied().filter(|&i| g.edge(i).entry.pool.reference == PoolRef::Contract(WBNB_USDT_V2)).collect();
    let (via, st1, _) = cycle_enum::run(&p.ctx, &g, (&mut rates, &mut bounds), &hub, &lim);
    let through: HashSet<Vec<u8>> = found
        .iter()
        .filter(|f| f.hops.iter().any(|&(i, _)| hub.contains(&i)))
        .map(|f| f.key.clone())
        .collect();
    assert_eq!(via.iter().map(|f| f.key.clone()).collect::<HashSet<_>>(), through, "хаб-ребро: не те круги");
    assert!(!through.is_empty() && st1.starts == hub.len() as u64);
    // (3) пределы: ветвей — 1; срок — истёк.
    let one = Limits { branches: 1, ..lim };
    let (_, st2, _) = cycle_enum::run(&p.ctx, &g, (&mut rates, &mut bounds), &all, &one);
    assert!(st2.cut > 0 && st2.cut_pools > 0, "отрезанное пределом ветвей не посчитано: {st2:?}");
    let past = Limits { max_len: 4, branches: 100_000, deadline: Instant::now() };
    let (_, st3, left3) = cycle_enum::run(&p.ctx, &g, (&mut rates, &mut bounds), &all, &past);
    assert!(st3.timed_out && left3 == all, "срок: необработанные рёбра не вернулись");
}

/// Проход по вселенной экземпляра с биржами. Ошибок нет (паника — тест).
async fn uni_pass(p: &Parts) -> Vec<cycle_scan_uni::UniSignal> {
    let u = p.universe();
    let mut q = p.quoting_of(&u, false);
    let gas = U256::from(1_000_000_000u64);
    q.plan_gas = Some(gas);
    cycle_scan_uni::scan(&q, gas, &u.scan, &u.changed).await.expect("проход вселенной")
}

/// Ключ ядра сигнала (база не входит). Ошибок нет.
fn key_of(s: &arb::venues::bsc_dex::quote::cycle::CycleSignal) -> String {
    arb::core::cycle_state::key(&cycle_view::to_dex_cycle(&VenueId("bsc_dex".into()), s))
}

#[tokio::test]
async fn universe_signals_not_poorer_and_wait_by_event() {
    let p = market(false).await;
    let gas = U256::from(1_000_000_000u64);
    let mut q = p.quoting();
    q.plan_gas = Some(gas);
    let before: HashSet<String> = cycle_scan::scan(&q, gas).await.expect("прежний проход").iter().map(key_of).collect();
    assert!(!before.is_empty(), "прежний проход без сигналов — сравнивать нечего");
    let after = uni_pass(&p).await;
    let keys: HashSet<String> = after.iter().map(|s| key_of(&s.sig)).collect();
    assert!(before.is_subset(&keys), "сигналы по вселенной беднее: пропали {:?}", before.difference(&keys).collect::<Vec<_>>());
    let line = cycle_tally::last("bsc_dex");
    let _ = writeln!(std::io::stderr(), "dexdex_enum замер прохода: {}", line.first().map(|l| l.1.to_string()).unwrap_or_default());
    // (5) BTCB не проверен — круги через BTCB ждут, предмет — в отборе проверок.
    let u = p.universe();
    let has_btcb = |v: &[cycle_scan_uni::UniSignal]| v.iter().any(|s| s.sig.hops.iter().any(|h| h.token_in == BTCB));
    assert!(!has_btcb(&after), "круг через непроверенный BTCB дал сигнал");
    assert!(u.scan.lock().await.subjects().1.contains(&BTCB), "BTCB не в отборе проверок");
    // Итог проверки налогов — без изменения пулов круг считается.
    p.checks.set_coin(coin(BTCB, "BTCB"));
    let again = uni_pass(&p).await;
    assert!(has_btcb(&again), "ждущий круг не посчитан по событию проверки налогов");
}
