//! Файл: tests/follow_order_common/mod.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд по review-2b «Перепроверка 2», С-2б-3 п. 3) — один прогон раздачи
//! блоков записи общей лентой квитанций (node/receipts_follow.rs deliver_then_follow) с последователем вселенной и без:
//! - подписки рынка читают задачи-читатели (как pools/group.rs forward): момент получения каждого лога — до того, как
//!   читатель вернулся за следующим (подтверждение, node/log_rx.rs);
//! - у последователя — наблюдатель начал разбора (watch_starts): номер блока и момент начала;
//! - итог: для каждого блока — время «вход в раздачу → последний лог блока у читателя рынка» (мкс, для печати) и, с
//!   последователем, порядок: последний лог блока N получен рынком НЕ ПОЗЖЕ начала разбора N последователем.
//!
//! прогон кончается, когда последователь разобрал последний блок окна (прогоны не перекрываются);
//! check — с паузой 20 мс и на догоне по 15 чередующихся прогонов без последователя и с ним (30 пачек вселенной):
//! порядок по каждому блоку — требование; время — только строка для печати.
//! Кто вызывает: tests/dexdex_shared_feed.rs (market_receives_logs_no_later_with_universe_follower).
//! От чего зависит: arb::venues::bsc_dex::node::{receipts, events_lag, log_filter}, arb::venues::bsc_dex::ctx.

#![allow(dead_code)]

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::node::events_lag::EventsLag;
use arb::venues::bsc_dex::node::log_filter::Filter;
use arb::venues::bsc_dex::node::receipts::Feed;

/// Итог прогона.
struct Round {
    /// Время до последнего лога блока у читателя рынка (мкс) — по блокам с логами рынка.
    pub got_us: Vec<u128>,
    /// Блоки с логами рынка, где последователь начал разбор РАНЬШЕ, чем рынок получил последний лог: (блок, мкс).
    pub early: Vec<(u64, u128)>,
    /// Блоки, разбор которых последователь не начал.
    pub missed: Vec<u64>,
    /// Задержка начала разбора последователем после последнего лога рынка (мкс) — для печати.
    pub after_us: Vec<u128>,
    /// Политика потока разбора последователя (idle_policy).
    pub policy: Option<Option<&'static str>>,
}

/// Прогон: блоки `blocks`, фильтры подписок рынка `market` и вселенной `universe`; `follow` — окружение (предел счёта
/// cpu.threads_max, журнал) и число пачек вселенной; `pause` — пауза между блоками (None — догон). Ошибок нет.
async fn round(
    blocks: &[(u64, Vec<Value>)],
    market: &[Value],
    universe: &[Value],
    follow: Option<(&Ctx, usize)>,
    pause: Option<Duration>,
) -> Round {
    let feed = Feed::with_lag(EventsLag::default());
    let conn = feed.open_idle();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, Instant)>();
    for fv in market {
        let mut sub = conn.subscribe(&json!(["logs", fv])).unwrap();
        let tx = tx.clone();
        tokio::spawn(async move {
            while let Some(raw) = sub.rx.recv_own().await {
                let at = Instant::now();
                let v: Value = serde_json::from_str(raw.get()).unwrap();
                let n = u64::from_str_radix(v["blockNumber"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
                let _ = tx.send((n, at));
            }
        });
    }
    // Подписки вселенной как в коде: пачки пулов (фильтры pools/group.rs) и наблюдатель событий создания; их приёмники
    // живы, но не читаются (раздача последователя идёт полностью).
    let (mut keep, mut starts, mut follower) = (Vec::new(), None, None);
    if let Some((ctx, batches)) = follow {
        let f = feed.follower(EventsLag::default(), ctx.clone());
        starts = Some(f.watch_starts());
        for _ in 0..batches {
            let h = f.open_idle();
            let subs: Vec<_> = universe.iter().map(|fv| h.subscribe(&json!(["logs", fv])).unwrap()).collect();
            keep.push((h, subs));
        }
        follower = Some(f);
    }
    let want: Vec<usize> = blocks
        .iter()
        .map(|(_, l)| market.iter().map(|fv| l.iter().filter(|x| Filter::new(fv).matches(x)).count()).sum())
        .collect();
    let mut t0 = HashMap::new();
    let mut last: HashMap<u64, (usize, Instant)> = HashMap::new();
    for ((n, l), w) in blocks.iter().zip(&want) {
        let copy = l.clone();
        let t = Instant::now();
        feed.deliver_then_follow(copy, *n);
        t0.insert(*n, (t, *w));
        if let Some(p) = pause
            && *w > 0
        {
            take(&mut rx, &mut last, *n, *w).await;
            tokio::time::sleep(p).await;
        }
    }
    for (n, (_, w)) in &t0 {
        take(&mut rx, &mut last, *n, *w).await;
    }
    let mut r = Round { got_us: Vec::new(), early: Vec::new(), missed: Vec::new(), after_us: Vec::new(), policy: None };
    for (n, (t, w)) in &t0 {
        if *w > 0 {
            r.got_us.push(last[n].1.duration_since(*t).as_micros());
        }
    }
    if let (Some(mut s), Some(f)) = (starts, follower) {
        let mut begun: HashMap<u64, Instant> = HashMap::new();
        while begun.len() < blocks.len() {
            match tokio::time::timeout(Duration::from_secs(10), s.recv()).await {
                Ok(Some((n, at))) => {
                    begun.entry(n).or_insert(at);
                }
                _ => break,
            }
        }
        for (n, (_, w)) in &t0 {
            let Some(b) = begun.get(n) else {
                r.missed.push(*n);
                continue;
            };
            if *w == 0 {
                continue;
            }
            let got = last[n].1;
            match b.checked_duration_since(got) {
                Some(d) => r.after_us.push(d.as_micros()),
                None => r.early.push((*n, got.duration_since(*b).as_micros())),
            }
        }
        r.policy = f.idle_policy();
        // Прогоны не перекрываются: следующий начинается, когда последователь разобрал весь свой блок окна.
        if let (Some((h, _)), Some((n, _))) = (keep.first(), blocks.last()) {
            let want = json!(format!("0x{n:x}"));
            for _ in 0..10_000 {
                if h.request("eth_blockNumber", &json!([])).await.ok() == Some(want.clone()) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    }
    drop(keep);
    r
}

/// Срок ожидания читателей рынка последователем (С-2б-5: без него блок не разбирается) — с большим запасом: читатели
/// теста — переносчики, срок здесь не должен сработать. Ошибок нет (паника теста — настройка не записалась).
pub async fn wait_set(ctx: &Ctx) {
    let at = arb::settings::scope::Scope::Venue("bsc_dex".into());
    ctx.settings.set("dex_dex.follow_wait_max_ms", at, Some(json!(60_000)), "тест").await.unwrap();
}

/// Ждёт `w` логов блока `n` у читателей рынка (учёт — число и последний момент по блокам). Ошибок нет.
async fn take(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<(u64, Instant)>,
    last: &mut HashMap<u64, (usize, Instant)>,
    n: u64,
    w: usize,
) {
    while last.get(&n).map_or(0, |x| x.0) < w {
        let (b, at) = rx.recv().await.unwrap();
        let e = last.entry(b).or_insert((0, at));
        e.0 += 1;
        e.1 = e.1.max(at);
    }
}

/// Проверка С-2б-3 п. 3 (см. шапку): `ctx` — окружение с cpu.threads_max и сроком (wait_set). Возвращает: строку замера (медиана/p99, мкс).
/// Ошибки: паника теста — блок не начат, начат раньше получения рынком, политика потока не понижена.
pub async fn check(blocks: &[(u64, Vec<Value>)], market: &[Value], universe: &[Value], ctx: &Ctx) -> String {
    let (mut line, mut policy) = (String::new(), None);
    for (mode, pause) in [("пауза 20 мс", Some(Duration::from_millis(20))), ("догон", None)] {
        let (mut a, mut b, mut after) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..15 {
            a.extend(round(blocks, market, universe, None, pause).await.got_us);
            let r = round(blocks, market, universe, Some((ctx, 30)), pause).await;
            assert!(r.missed.is_empty(), "{mode}: последователь не начал разбор блоков {:?}", r.missed);
            assert!(r.early.is_empty(), "{mode}: последователь начал разбор раньше, чем рынок получил блок: {:?}", r.early);
            assert!(matches!(r.policy, Some(Some(_))), "{mode}: политика потока разбора не понижена: {:?}", r.policy);
            policy = r.policy.flatten();
            b.extend(r.got_us);
            after.extend(r.after_us);
        }
        let ((am, ap), (bm, bp), (fm, fp)) = (stats(a), stats(b), stats(after));
        line = format!("{line}; {mode}: без вселенной {am}/{ap}, с последователем {bm}/{bp}, разбор после рынка {fm}/{fp}");
    }
    format!("{line}; поток разбора: {policy:?}")
}

/// Медиана и p99 (мкс; пусто — нули). Ошибок нет.
fn stats(mut v: Vec<u128>) -> (u128, u128) {
    if v.is_empty() {
        return (0, 0);
    }
    v.sort_unstable();
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.99))
}
