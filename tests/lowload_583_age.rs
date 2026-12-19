//! Файл: tests/lowload_583_age.rs
//! Что делает: решение 583 (B, требование судьи 19.12) — проход налогов длиннее tax.max_age_s не даёт годной монете
//! истечь. Числа — живой журнал бота Ethereum 8792 19.12.2026: «Проверка налогов (первый проход): прошло 505, не прошло 6,
//! ждут 33» — 544 монеты, перезапуск 12:16, сводка 14:38:44 (8 524 с, ≈ 15 669 мс на монету); tax.max_age_s = 7200,
//! tax.recheck_interval_s = 3600 (как у живого бота). Проход во времени ведётся моментами `now` (Order::new_at / next_at,
//! check/probe_order.rs): каждая выданная монета получает замер «сейчас» (проба прошла — узел успевает за темпом), время
//! идёт на одну пробу (пачка H из P монет — тоже одна проба). Запас — время прохода × check.recheck_reserve_k = 1 (критика
//! реализации Б2). Проверки:
//! - P = 1: монеты без замера не ниже повторов — измерены все 544 (с запасом «час» было ≈ 229);
//! - P = 3: измерены все и за 3 × tax.max_age_s ни один замер «налоги известны» не старше tax.max_age_s;
//! - без check.recheck_reserve_k (только порядок по возрасту) проход по одной даёт истёкшие замеры (как 8792 в 15:23).
//!
//! Окружение — запись маршрута CAKE routes_2026-10-29 (tests/route_common, настоящая SQLite); монеты — условные адреса
//! без пулов (ярус 2, порядок только по возрасту).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::check::{probe_order, state}.

mod route_common;

use alloy_primitives::{Address, B256, U256};
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::probe_order::Order;
use arb::venues::bsc_dex::check::tax_age_due::{self, checked};
use arb::venues::bsc_dex::parts::Parts;

use route_common::USDT;

/// Монет в первом проходе 8792 (505 + 6 + 33).
const COINS: u64 = 544;
/// Время пробы одной монеты, мс: 8 524 с / 544.
const STEP_MS: i64 = 15_669;
/// tax.max_age_s живого бота.
const MAX_AGE: i64 = 7200;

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

/// Проход за проходом 3 × tax.max_age_s пачками по `par` монет (H): пачка занимает время одной пробы, её монеты получают
/// замер на конец пачки; среднее время пробы — в счётчики C (как tax_pass.rs). Возвращает: (наибольший возраст замера
/// за всё время, с; монет с замером). Ошибок нет.
async fn simulate(p: &Parts, par: usize) -> (i64, usize) {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let list: Vec<(Address, String)> =
        (1..=COINS).map(|i| (Address::from_word(B256::from(U256::from(i))), format!("T{i}"))).collect();
    let start = Utc::now();
    let end = start + Duration::seconds(3 * MAX_AGE);
    let (mut now, mut worst) = (start, 0i64);
    p.checks.progress().timed(STEP_MS as u64, par as u64);
    while now < end {
        let mut o = Order::new_at(&pp, &list, USDT, now).await;
        loop {
            let batch: Vec<Address> = (0..par).map_while(|_| o.next_at(&pp, now)).map(|x| x.0).collect();
            if batch.is_empty() {
                break;
            }
            now += Duration::milliseconds(STEP_MS);
            p.checks.progress().timed(STEP_MS as u64, batch.len() as u64);
            batch.iter().for_each(|a| p.checks.set_coin(known(*a, now)));
            let oldest = list.iter().filter_map(|(c, _)| checked(&p.checks, c)).map(|t| (now - t).num_seconds()).max();
            worst = worst.max(oldest.unwrap_or(0));
            if now >= end {
                break;
            }
        }
    }
    (worst, list.iter().filter(|(c, _)| checked(&p.checks, c).is_some()).count())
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
async fn all_coins_measured_one_by_one() {
    // P = 1: проход 8 524 с длиннее tax.max_age_s — истечение неизбежно (темп узла), но монеты без замера не ниже повторов:
    // измерены все 544 (до правки Б2 — ≈ 229).
    let (_, measured) = simulate(&env().await, 1).await;
    assert_eq!(measured as u64, COINS, "измерены все монеты");
}

#[tokio::test]
async fn parallel_three_keeps_all_fresh() {
    // P = 3 (H, советуемое для eth_dex): измерены все и ни один замер не старше tax.max_age_s за 3 × 7200 с.
    let (worst, measured) = simulate(&env().await, 3).await;
    assert_eq!(measured as u64, COINS);
    assert!(worst <= MAX_AGE, "замер старше tax.max_age_s: {worst} с");
}

#[tokio::test]
async fn without_reserve_pass_expires() {
    // Без check.recheck_reserve_k (порядок только по возрасту) тот же проход по одной — замеры старше 7200 с.
    let p = route_common::parts().await;
    p.ctx.settings.set("tax.max_age_s", Scope::Global, Some(json!(MAX_AGE)), "тест").await.unwrap();
    let (worst, _) = simulate(&p, 1).await;
    assert!(worst > MAX_AGE, "проход 8 524 с даёт замер старше 7200 с: {worst}");
}
