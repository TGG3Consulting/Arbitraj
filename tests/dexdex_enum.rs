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
//! (4) регресс «до/после» (З1, К15а; суд С-5-1): экземпляр с биржами, у части рыночных пулов глубина рынка появляется
//!     позже — проход по вселенной откладывает их до глубины и затем не беднее прежнего прохода по рынку
//!     (cycle_scan.rs scan): каждый ключ прежних есть;
//! (5) ждущий круг (Б6): налоги BTCB не проверены — круги через BTCB ждут (cycle_wait.rs, предмет — в отборе проверок);
//!     итог проверки налогов (новое поколение итогов) — тот же круг считается в следующем проходе без изменения пулов;
//! (5а) пул без глубины рынка на новом поколении (граф вселенной его не видит) — в следующий проход, не теряется;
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

/// Рынок из записи с настройками циклов. Принимает: токен, налоги которого не проверены (None — все проверены).
/// Ошибок нет.
async fn market(skip: Option<Address>) -> Parts {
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
        ("dex_dex.max_cycles_memory", json!(1000)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(wbnb)),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        if skip != Some(t) {
            p.checks.set_coin(coin(t, n));
        }
    }
    // Подбор входа сигнала (cycle_opt.rs): записаны тики пулов V3 только около текущей цены — вход ищется на (0, верх].
    p.ctx.settings.set("size.refine_steps", Scope::Global, Some(json!(20)), "тест").await.unwrap();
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
    let p = market(None).await;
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
    // Рынок строит свой граф на своём пути — глубина его пулов в его книге на текущем поколении; вселенная её только
    // читает (И1, registry_peer.rs depth_r: нет слота рынка — ребро пропускается до следующего поколения).
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    uni_only(p).await
}

/// Проход по вселенной без построения графа рынком. Ошибок нет (паника — тест).
async fn uni_only(p: &Parts) -> Vec<cycle_scan_uni::UniSignal> {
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

/// Токен круга со строгим верхом ρ ≥ 1 (не CAKE — его налоги проверены в route_common) — для ждущего круга. Ошибок нет.
async fn waiting_token() -> Address {
    let p = market(None).await;
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф");
    let all: Vec<usize> = (0..g.len()).collect();
    let mut rates = cycle_rate::Rates::new(&g, p.registry.depth());
    let mut bounds = cycle_bound::Bounds::new(&g);
    let lim = Limits { max_len: 4, branches: 100_000, deadline: Instant::now() + Duration::from_secs(60) };
    let (found, _, _) = cycle_enum::run(&p.ctx, &g, (&mut rates, &mut bounds), &all, &lim);
    let mut ts: Vec<Address> = found.iter().flat_map(|f| f.hops.iter().map(|h| h.1)).filter(|t| *t != CAKE).collect();
    ts.sort();
    *ts.first().expect("на записи нет круга со строгим верхом ρ ≥ 1")
}

#[tokio::test]
async fn universe_signals_not_poorer_and_wait_by_event() {
    // (4) регресс: все налоги проверены (С7 — база проверяется, как все токены). Суд С-5-1: у части рыночных пулов
    // глубина рынка появляется позже — сначала рынок держит 4 пула и считает их глубину, потом подписывает ещё 2
    // (CAKE-BTCB, BTCB-WBNB): вселенная их откладывает до глубины рынка и не теряет.
    let p0 = market(None).await;
    let late = [PoolRef::Contract(CAKE_BTCB_UNI), PoolRef::Contract(BTCB_WBNB_PCS)];
    let back: Vec<_> = late.iter().map(|r| p0.registry.get(r).expect("пул записи")).collect();
    p0.registry.retain(|e| !late.contains(&e.pool.reference));
    let _ = uni_pass(&p0).await;
    for e in back {
        p0.registry.put(e);
    }
    let _ = uni_only(&p0).await;
    {
        let u0 = p0.universe();
        let m = u0.scan.lock().await;
        assert!(late.iter().all(|r| m.no_depth.contains(r) && m.pending.contains_key(r)), "пулы без глубины рынка не отложены");
    }
    // Б1 (суд С-5-1): вселенная создана, но служба не идёт (нет своего сеанса и фонового графа вселенной) — котировка
    // и проход циклов прежние (рынок), граф вселенной не строится.
    assert!(!arb::venues::bsc_dex::universe_link::live(&p0.ctx, &p0.universe()));
    assert!(p0.cycle_quoting().reg.peer().is_none(), "служба вселенной не идёт, а котировка циклов не прежняя");
    // Прежний путь — граф рынка с расчётом глубины (теперь глубина поздних пулов у рынка есть).
    let gas = U256::from(1_000_000_000u64);
    let mut q = p0.quoting();
    q.plan_gas = Some(gas);
    let before: HashSet<String> = cycle_scan::scan(&q, gas).await.expect("прежний проход").iter().map(key_of).collect();
    // Без новых событий пулов: глубина появилась — рёбра в графе вселенной, круги через поздние пулы перебраны.
    let after = uni_only(&p0).await;
    {
        let u0 = p0.universe();
        let m = u0.scan.lock().await;
        assert!(m.no_depth.is_empty() && late.iter().all(|r| !m.pending.contains_key(r)), "глубина рынка появилась — пулы всё ещё отложены");
    }
    let keys: HashSet<String> = after.iter().map(|s| key_of(&s.sig)).collect();
    assert!(before.is_subset(&keys), "сигналы по вселенной беднее: пропали {:?}", before.difference(&keys).collect::<Vec<_>>());
    let line = cycle_tally::last("bsc_dex");
    let _ = writeln!(
        std::io::stderr(),
        "dexdex_enum замер прохода: сигналов прежнего прохода {} по вселенной {}; итог {}",
        before.len(), after.len(), line.first().map(|l| l.1.to_string()).unwrap_or_default()
    );
    // (5) налоги t не проверены — круги через t ждут проверки, t — в отборе проверок.
    let t = waiting_token().await;
    let p = market(Some(t)).await;
    // Рынок ещё не посчитал глубину своих пулов — в графе вселенной их нет: изменённые пулы ждут следующего прохода
    // (не теряются), кругов пока нет.
    let u = p.universe();
    assert!(uni_only(&p).await.is_empty());
    {
        let m = u.scan.lock().await;
        assert!(m.kept.is_empty() && !m.pending.is_empty(), "пулы без глубины рынка потеряны, а не отложены");
    }
    // Рынок посчитал — без новых событий пулов круги находятся.
    let after = uni_pass(&p).await;
    let waits_tax = |m: &arb::venues::bsc_dex::quote::cycle_wait::Memory| {
        m.kept.values().any(|k| matches!(k.wait, Some((arb::venues::bsc_dex::quote::cycle_wait::Kind::Tax(_), _))))
    };
    assert!(!after.iter().any(|s| s.sig.hops.iter().any(|h| h.token_in == t)), "круг через непроверенный токен дал сигнал");
    {
        let m = u.scan.lock().await;
        assert!(!m.kept.is_empty(), "проход вселенной не нашёл кругов (граф вселенной пуст?)");
        assert!(waits_tax(&m) && m.subjects().1.contains(&t), "круг через непроверенный токен не ждёт проверки налогов");
    }
    // Итог проверки налогов — без изменения пулов ждущий круг считается (ждать налогов больше нечего).
    p.checks.set_coin(coin(t, "T"));
    let again = uni_pass(&p).await;
    assert!(!waits_tax(&*u.scan.lock().await), "ждущий круг не посчитан по событию проверки налогов");
    let _ = writeln!(std::io::stderr(), "dexdex_enum ждущий: токен {t:#x}, сигналов после проверки {}", again.len());
}
