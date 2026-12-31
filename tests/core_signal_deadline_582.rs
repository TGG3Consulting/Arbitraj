//! Файл: tests/core_signal_deadline_582.rs
//! Что делает: решение 582, часть D — тест T5 на уровне прохода монеты (core/evaluate_order.rs step, merge, store;
//! core/signal_deadline.rs dex, alive). put_at и T6 — tests/core_signal_deadline_582_mem.rs.
//! T5 (граница Б7): k = 6 направлений, котировка DEX одного всегда дольше срока T — она ждёт место в НАСТОЯЩЕЙ очереди
//! узла (node/queue.rs Pace) за тяжёлым местом; проход 1 её режет (отвязана, метка жива), остальные «не начаты»; проход 2 —
//! остальные пять первыми и посчитаны, медленное пропущено (жива); у медленного не больше одного билета в очереди узла
//! (дубля нет); место освободилось — отвязанная доживает, метка снимается. Без срока — работа ждётся как раньше, меток нет.
//! Порядок Н18: площадки события пула (сначала отложенные), прочие отложенные, остальные; без отложенных — pool_first.
//! И6 — сторож текста: в evaluate.rs ветка «отложено» уходит дальше (continue) раньше дозревания, сигнала, кандидата и
//! эпизода (сквозной проход ядра с площадкой DEX — ждёт записи: записанной котировки DEX через ядро нет).
//! Котировки — без данных площадок (длительность — занятое место очереди узла); проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{evaluate_order, signal_deadline, quote_cache, tick_plan, types},
//! arb::venues::bsc_dex::node::queue (Pace), arb::gateway::urgency, src/core/evaluate.rs (текст).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use arb::core::evaluate_order::{self as order, Pass, Step, Why};
use arb::core::signal_deadline;
use arb::core::types::{Asset, Direction, VenueId};
use arb::gateway::urgency::Urgency as C;
use arb::venues::bsc_dex::node::queue::Pace;
use tokio::time::Instant;

/// Срок прохода T (параметр теста).
const T: Duration = Duration::from_millis(100);
/// Время быстрой котировки.
const FAST: Duration = Duration::from_millis(10);

fn v(id: &str) -> VenueId {
    VenueId(id.into())
}

/// Монета живой сделки 8792 19.12 (20261219113707580WOO, calcstop/facts.md).
fn coin() -> Asset {
    Asset { chain: None, ticker: "WOO".into(), contract: None }
}

/// Шесть направлений монеты: DEX ↔ биржи (биржи бота 8792 — binance, mexc; площадка DEX — eth_dex).
fn dirs() -> Vec<Direction> {
    let d = |a: &str, b: &str| Direction { asset: coin(), buy_on: v(a), sell_on: v(b), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    vec![
        d("eth_dex", "binance"),
        d("binance", "eth_dex"),
        d("eth_dex", "mexc"),
        d("mexc", "eth_dex"),
        d("binance", "mexc"),
        d("mexc", "binance"),
    ]
}

/// Котировка стороны DEX: медленная ждёт место в очереди узла за занятым местом, быстрая — FAST.
async fn quote(owner: usize, d: Direction, pace: Pace, slow: bool) -> Result<u32, String> {
    let work = async move {
        if slow {
            pace.take(C::Quote, Duration::from_millis(1), 0.0).await;
        } else {
            tokio::time::sleep(FAST).await;
        }
        Ok::<u32, String>(1)
    };
    let cut = Arc::new(AtomicBool::new(false));
    signal_deadline::dex(owner, &d, true, work, cut, || Err("срок".into())).await
}

/// Один проход монеты: порядок (merge), шаг под сроком каждого направления, отложенные — в память. Возвращает:
/// посчитанные по порядку и итог прохода.
async fn pass(owner: usize, all: &[Direction], pace: &Pace, slow: &Direction, limit: Option<Duration>) -> (Vec<Direction>, Pass) {
    let seq = order::merge(order::take(owner, &coin()), all, all.to_vec(), &HashSet::new());
    let deadline = limit.map(|t| Instant::now() + t);
    let mut p = Pass::default();
    let mut done = vec![];
    for d in seq {
        let work = quote(owner, d.clone(), pace.clone(), &d == slow);
        match order::step(owner, &d, deadline, work).await {
            Step::Ready(_) => {
                p.ready(&d);
                done.push(d);
            }
            Step::Deferred(why) => p.defer(&d, why),
        }
    }
    let result = Pass { ready: p.ready.clone(), not_started: p.not_started.clone(), cut: p.cut.clone() };
    order::store(owner, &coin(), p.into_left());
    (done, result)
}

/// Ждущих в очереди узла всего.
fn tickets(pace: &Pace) -> usize {
    pace.snapshot().waiting.iter().sum()
}

/// T5: одно направление всегда дольше срока — пять других посчитаны не позже 2-го прохода, дубля котировки нет.
#[tokio::test(start_paused = true)]
async fn slow_direction_does_not_block_the_rest() {
    let owner = 582_001;
    let all = dirs();
    let slow = all[0].clone();
    let pace = Pace::default();
    // Место узла занято на 20·T (как пауза 429) — котировка медленного ждёт за ним.
    pace.take(C::Background, T * 20, 0.0).await;
    let (done1, p1) = pass(owner, &all, &pace, &slow, Some(T)).await;
    assert!(done1.is_empty(), "проход 1: медленное первым съело срок, посчитано {done1:?}");
    assert_eq!(p1.cut, vec![slow.clone()], "проход 1: медленное срезано");
    assert_eq!(p1.not_started.len(), 5, "проход 1: остальные не начаты");
    assert!(signal_deadline::alive(owner, &slow), "метка отвязанной котировки");
    assert_eq!(tickets(&pace), 1, "проход 1: один билет медленного");
    let (done2, p2) = pass(owner, &all, &pace, &slow, Some(T)).await;
    assert_eq!(done2, all[1..].to_vec(), "проход 2: пять быстрых первыми, по прежнему порядку");
    assert_eq!(p2.cut, vec![slow.clone()], "проход 2: медленное пропущено — котировка жива");
    assert_eq!(tickets(&pace), 1, "проход 2: дубля билета нет");
    // Пауза кончилась — отвязанная доживает и снимает метку.
    tokio::time::sleep(T * 21).await;
    for _ in 0..100 {
        if !signal_deadline::alive(owner, &slow) {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(!signal_deadline::alive(owner, &slow), "метка снята после конца котировки");
    assert_eq!(tickets(&pace), 0, "билет медленного выдан");
    let (done3, _) = pass(owner, &all, &pace, &slow, Some(T)).await;
    assert_eq!(done3.first(), Some(&slow), "проход 3: отложенное медленное — первым");
}

/// Без срока (profit.calc_timeout_ms не задан) — медленная котировка ждётся, отвязки и меток нет.
#[tokio::test(start_paused = true)]
async fn no_limit_waits_as_before() {
    let owner = 582_002;
    let all = dirs();
    let pace = Pace::default();
    pace.take(C::Background, T * 5, 0.0).await;
    let (done, p) = pass(owner, &all, &pace, &all[0], None).await;
    assert_eq!(done, all, "без срока посчитаны все");
    assert!(p.cut.is_empty() && p.not_started.is_empty());
    assert!(order::take(owner, &coin()).is_empty(), "отложенных нет");
}

/// Н18: площадки события пула (сначала отложенные), прочие отложенные, остальные; без отложенных — pool_first.
#[test]
fn order_keeps_pool_first() {
    let all = dirs();
    let first: HashSet<VenueId> = [v("mexc")].into();
    let left = vec![(all[5].clone(), Why::NotStarted), (all[1].clone(), Why::NotStarted), (all[2].clone(), Why::Cut)];
    let got = order::merge(left, &all, all.clone(), &first);
    // Площадка события пула mexc: отложенные с ней (5, 2), затем прочие с ней (3, 4); прочие отложенные (1); остальные (0).
    let want: Vec<Direction> = [5, 2, 3, 4, 1, 0].iter().map(|i| all[*i].clone()).collect();
    assert_eq!(got, want);
    let mut plain = all.clone();
    order::pool_first(&mut plain, &first);
    assert_eq!(order::merge(vec![], &all, all.clone(), &first), plain, "без отложенных — как решение 322");
    // Отложенного направления больше нет у монеты — выбрасывается.
    let gone = Direction { asset: coin(), buy_on: v("gate"), sell_on: v("eth_dex"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    assert_eq!(order::merge(vec![(gone, Why::Cut)], &all, all.clone(), &HashSet::new()), all);
}

/// И6 — сторож текста evaluate.rs: «отложено» уходит дальше раньше дозревания, сигнала, кандидата и эпизода.
#[test]
fn deferred_skips_signal_state() {
    let p = format!("{}/src/core/evaluate.rs", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("в evaluate.rs нет «{s}»"));
    let deferred = at("Step::Deferred(why) => {");
    let cont = at("continue;");
    assert!(deferred < cont, "ветка «отложено» — с continue");
    for later in ["take_fired(&dir)", "update_with(", "candidates::enqueue(", "episode_run::failed(", "spreads).insert("] {
        assert!(cont < at(later), "«{later}» должно идти после ветки «отложено»");
    }
}


/// Б1 критики реализации (суд): часть D не шлёт уведомлений вовсе — core.signal_timeout только журнал (при чередовании
/// медленных и чистых монет строка открывается заново через T, уведомление шло бы каждые ~T). Значит, за любые 10·T при
/// любом чередовании — 0 уведомлений из D (простой ловит сторож: R4 → core.calc_stalled, одно на простой). Сторож
/// текста: ни в одном файле D нет отправки уведомления; события core.signal_timeout нет в каталоге уведомлений.
#[test]
fn part_d_sends_no_notifications() {
    let root = env!("CARGO_MANIFEST_DIR");
    for f in [
        "evaluate.rs",
        "evaluate_order.rs",
        "signal_deadline.rs",
        "side_quote.rs",
        "signal_timeout_log.rs",
        "prices.rs",
        "signal_dex.rs",
        "quote_cache.rs",
    ] {
        let p = format!("{root}/src/core/{f}");
        let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
        for call in [".notify(", ".notify_tagged(", ".notify_acts(", "notifier."] {
            assert!(!text.contains(call), "{f}: отправка уведомления «{call}» в части D");
        }
    }
    assert!(arb::notify::catalog::find("core.signal_timeout").is_none(), "core.signal_timeout — только журнал");
}
