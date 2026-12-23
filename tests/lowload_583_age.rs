//! Файл: tests/lowload_583_age.rs
//! Что делает: решение 583 (B, требование судьи 19.12) — проход налогов длиннее tax.max_age_s не даёт годной монете
//! истечь. Числа — живой журнал бота Ethereum 8792 19.12.2026: «Проверка налогов (первый проход): прошло 505, не прошло 6,
//! ждут 33» — 544 монеты, перезапуск 12:16, сводка 14:38:44 (8 524 с, ≈ 15 669 мс на монету); tax.max_age_s = 7200,
//! tax.recheck_interval_s = 3600 (как у живого бота). Проход во времени ведётся моментами `now` (Order::new_at / next_at,
//! check/probe_order.rs; между проходами — tax_age_due::step_at): каждая выданная монета получает замер «сейчас» (проба
//! прошла), время идёт на одну пробу (пачка H из P монет — тоже одна проба). Запас — время прохода ×
//! check.recheck_reserve_k = 1 (критика реализации Б2). Цикл — как tax_cycle.rs: PASSES полных проходов с перепроверкой «на
//! сроке» между ними; выход — по концу проходов, не по времени (Б3). Проверки:
//! - каждый полный проход кончается (не больше двух проб на монету) и меряет все монеты: P = 1; P = 3; P = 3 с пачкой в
//!   1,3 раза дольше; P = 3 и 700 монет;
//! - возраст каждого замера: P = 3 — не старше tax.max_age_s во всех трёх случаях; P = 1 (проход дольше срока) — не
//!   старше самого долгого прохода;
//! - не посещённая монета, дошедшая до запаса во время прохода, — в ярус 0;
//! - без check.recheck_reserve_k (только порядок по возрасту) проход по одной даёт истёкшие замеры (как 8792 в 15:23).
//!
//! Окружение — запись маршрута CAKE routes_2026-10-29 (tests/route_common, настоящая SQLite); монеты — условные адреса
//! без пулов (ярус 2, порядок только по возрасту).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::check::{probe_order, state}.

mod route_common;

use std::collections::HashSet;

use alloy_primitives::{Address, B256, U256};
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::probe_order::Order;
use arb::venues::bsc_dex::check::tax_age_due::{self, checked};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::listen::Pools;

use route_common::USDT;

/// Монет в первом проходе 8792 (505 + 6 + 33).
const COINS: u64 = 544;
/// Время пробы одной монеты, мс: 8 524 с / 544.
const STEP_MS: i64 = 15_669;
/// tax.max_age_s живого бота.
const MAX_AGE: i64 = 7200;
/// tax.recheck_interval_s живого бота.
const RECHECK: i64 = 3600;
/// Полных проходов в проверке.
const PASSES: usize = 4;

/// Замер «налоги известны» на момент `at`. Ошибок нет.
fn known(a: Address, at: DateTime<Utc>) -> CoinCheck {
    let z = rust_decimal::Decimal::ZERO;
    CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: Asset { chain: None, ticker: format!("T{a}"), contract: Some(a) },
        taxes: CheckState::Known(TokenTaxes { buy_pct: z, sell_pct: z, transfer_pct: z }),
        source: "тест".into(),
        checked_at: Some(at),
        wait: None,
    }
}

/// Итог хода цикла налогов во времени.
#[derive(Default)]
struct Run {
    /// Все монеты цикла.
    all: Vec<(Address, String)>,
    /// Проб в каждом полном проходе.
    visits: Vec<u64>,
    /// Самый долгий проход (полный или «Перепроверить»), с.
    longest: i64,
    /// Наибольший возраст замера любой монеты за всё время (после первого прохода замер есть у всех), с.
    worst: i64,
}

impl Run {
    /// Числа хода для сообщений проверок. Ошибок нет.
    fn text(&self) -> String {
        format!("пробы проходов {:?}, самый долгий проход {} с, старший замер {} с", self.visits, self.longest, self.worst)
    }
}

/// Один проход монет `list` пачками по `par` (check/probe_parallel.rs): пачка занимает `step_ms`, её монеты получают замер
/// на конец пачки, время — в счётчики C (как tax_pass.rs flush). Кончается, только когда порядок отдал None; больше
/// двух проб на монету — ошибка (Б3). Возвращает: проб. Ошибок нет.
async fn pass(pp: &Pools, list: &[(Address, String)], firsts: &HashSet<Address>, par: usize, step_ms: i64, now: &mut DateTime<Utc>, run: &mut Run) -> u64 {
    let (start, checks) = (*now, &pp.checks);
    let mut o = Order::new_at(pp, list, USDT, *now).await;
    o.first_checks(firsts);
    let mut visits = 0u64;
    loop {
        let batch: Vec<Address> = (0..par).map_while(|_| o.next_at(pp, *now)).map(|x| x.0).collect();
        if batch.is_empty() {
            break;
        }
        visits += batch.len() as u64;
        assert!(visits <= 2 * list.len() as u64, "проход не кончается: {visits} проб на {} монет", list.len());
        *now += Duration::milliseconds(step_ms);
        checks.progress().timed(step_ms as u64, batch.len() as u64);
        batch.iter().for_each(|a| checks.set_coin(known(*a, *now)));
        run.worst = run.worst.max(oldest(pp, &run.all, *now));
    }
    run.longest = run.longest.max((*now - start).num_seconds());
    visits
}

/// Возраст самого старого замера монет `all`, с. Ошибок нет.
fn oldest(pp: &Pools, all: &[(Address, String)], now: DateTime<Utc>) -> i64 {
    all.iter().filter_map(|x| checked(&pp.checks, &x.0)).map(|t| (now - t).num_seconds()).max().unwrap_or(0)
}

/// Цикл налогов как check/tax_cycle.rs: полный проход, затем tax.recheck_interval_s — монеты «на сроке»
/// (tax_age_due::step_at) в «Перепроверить», сон до ближайшего срока; снова полный проход. Кончается по числу полных
/// проходов (PASSES), а не по времени. Ошибок нет.
async fn cycle(p: &Parts, coins: u64, par: usize, step_ms: i64) -> Run {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let all: Vec<(Address, String)> =
        (1..=coins).map(|i| (Address::from_word(B256::from(U256::from(i))), format!("T{i}"))).collect();
    let (mut now, mut seen) = (Utc::now(), HashSet::new());
    let mut run = Run { all: all.clone(), ..Default::default() };
    let mut firsts: HashSet<Address> = all.iter().map(|x| x.0).collect();
    for _ in 0..PASSES {
        let v = pass(&pp, &all, &firsts, par, step_ms, &mut now, &mut run).await;
        run.visits.push(v);
        firsts.clear();
        assert!(all.iter().all(|x| checked(&p.checks, &x.0).is_some()), "после полного прохода измерены все монеты");
        let next = now + Duration::seconds(RECHECK);
        while now < next {
            let (due, sleep) = tax_age_due::step_at(&pp, &all, &mut seen, now);
            if due.is_empty() {
                let d = sleep.map_or(next - now, |d| Duration::from_std(d).unwrap().max(Duration::seconds(1)));
                now = next.min(now + d);
                run.worst = run.worst.max(oldest(&pp, &all, now));
                continue;
            }
            let list: Vec<_> = all.iter().filter(|x| due.contains(&x.0)).cloned().collect();
            pass(&pp, &list, &firsts, par, step_ms, &mut now, &mut run).await;
        }
    }
    run
}

/// Окружение со сроком и множителем запаса (tax.max_age_s = 7200, check.recheck_reserve_k = 1). Ошибок нет.
async fn env() -> Parts {
    let p = route_common::parts().await;
    p.ctx.settings.set("tax.max_age_s", Scope::Global, Some(json!(MAX_AGE)), "тест").await.unwrap();
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(tax_age_due::NAME, v, Some(json!("1")), "тест").await.unwrap();
    p
}

#[tokio::test]
async fn one_by_one_pass_ends() {
    // P = 1: проход 8 524 с длиннее tax.max_age_s — истечение неизбежно (темп узла), но каждый полный проход кончается и
    // меряет все монеты (до Б2 — ≈ 229; до Б3 второй проход не кончался); возраст — не больше прохода и срока.
    let run = cycle(&env().await, COINS, 1, STEP_MS).await;
    assert!(run.visits.iter().all(|v| *v >= COINS), "{}", run.text());
    assert!(run.longest > MAX_AGE, "проход длиннее срока — тот самый случай: {}", run.text());
    assert!(run.worst <= run.longest + STEP_MS / 1000 + 1, "замер старше самого долгого прохода: {}", run.text());
}

#[tokio::test]
async fn parallel_three_keeps_all_fresh() {
    // P = 3 (H, советуемое для eth_dex): числа 8792; пачка в 1,3 раза дольше (ждёт самую долгую пробу); 700 монет.
    for (coins, step) in [(COINS, STEP_MS), (COINS, STEP_MS * 13 / 10), (700, STEP_MS)] {
        let run = cycle(&env().await, coins, 3, step).await;
        assert!(run.visits.iter().all(|v| *v >= coins), "{coins} × {step} мс: {}", run.text());
        assert!(run.worst <= MAX_AGE, "{coins} × {step} мс: замер старше tax.max_age_s: {}", run.text());
    }
}

#[tokio::test]
async fn unvisited_due_coin_goes_first() {
    // Б3: не посещённая монета, дошедшая до запаса во время прохода, — ярус 0: раньше монет других ярусов.
    let p = env().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let [edge, old] = [route_common::CAKE, Address::repeat_byte(9)];
    let now = Utc::now();
    p.checks.progress().timed(100_000, 1); // 2 монеты × 100 с — запас 200 с
    p.checks.set_coin(known(edge, now));
    p.checks.set_coin(known(old, now - Duration::seconds(6900)));
    let list = vec![(edge, "CAKE".to_string()), (old, "OLD".to_string())];
    let first = |now: DateTime<Utc>, at: DateTime<Utc>| {
        let (pp, list) = (&pp, &list);
        async move { Order::new_at(pp, list, USDT, at).await.next_at(pp, now).unwrap().0 }
    };
    assert_eq!(first(now, now).await, edge, "до запаса: ребро графа (ярус 1) раньше прочих (ярус 2)");
    assert_eq!(first(now + Duration::seconds(150), now).await, old, "дошла до запаса после начала прохода — первой");
}

#[tokio::test]
async fn without_reserve_pass_expires() {
    // Без check.recheck_reserve_k (порядок только по возрасту) тот же цикл по одной — замеры старше 7200 с; проход конечен.
    let p = route_common::parts().await;
    p.ctx.settings.set("tax.max_age_s", Scope::Global, Some(json!(MAX_AGE)), "тест").await.unwrap();
    let run = cycle(&p, COINS, 1, STEP_MS).await;
    assert!(run.worst > MAX_AGE, "проход 8 524 с даёт замер старше 7200 с: {}", run.text());
    assert!(run.visits.iter().all(|v| *v == COINS), "без множителя повторов нет: {}", run.text());
}
