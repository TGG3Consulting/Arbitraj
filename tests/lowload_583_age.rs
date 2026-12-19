//! Файл: tests/lowload_583_age.rs
//! Что делает: решение 583 (B, требование судьи 19.12) — проход налогов длиннее tax.max_age_s не даёт годной монете
//! истечь. Числа — живой журнал бота Ethereum 8792 19.12.2026: «Проверка налогов (первый проход): прошло 505, не прошло 6,
//! ждут 33» — 544 монеты, перезапуск 12:16, сводка 14:38:44 (8 524 с, ≈ 15 669 мс на монету); tax.max_age_s = 7200,
//! tax.recheck_interval_s = 3600 (как у живого бота). Проход во времени ведётся моментами `now` (Order::new_at / next_at,
//! check/probe_order.rs): каждая выданная монета получает замер «сейчас» (проба прошла — узел успевает за темпом), время
//! идёт на одну пробу. Проверки:
//! - с запасом по сроку (tax_age_due.rs) за 3 × tax.max_age_s ни один замер «налоги известны» не старше tax.max_age_s;
//! - без tax.max_age_s (порядок только по возрасту, перепроверки по сроку нет) — тот же проход даёт истёкшие замеры
//!   (как живой бот в 15:23: все кандидаты отказаны «старше tax.max_age_s»).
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
use arb::venues::bsc_dex::check::tax_age_due::checked;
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

/// Проход за проходом 3 × tax.max_age_s. Возвращает: (наибольший возраст замера за всё время, с; монет с замером).
async fn simulate(p: &Parts) -> (i64, usize) {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let list: Vec<(Address, String)> =
        (1..=COINS).map(|i| (Address::from_word(B256::from(U256::from(i))), format!("T{i}"))).collect();
    let start = Utc::now();
    let (mut now, mut worst) = (start, 0i64);
    while now - start < Duration::seconds(3 * MAX_AGE) {
        let mut o = Order::new_at(&pp, &list, USDT, now).await;
        while let Some((a, _)) = o.next_at(&pp, now) {
            p.checks.set_coin(known(a, now));
            now += Duration::milliseconds(STEP_MS);
            let oldest = list.iter().filter_map(|(c, _)| checked(&p.checks, c)).map(|t| (now - t).num_seconds()).max();
            worst = worst.max(oldest.unwrap_or(0));
            if now - start >= Duration::seconds(3 * MAX_AGE) {
                break;
            }
        }
    }
    (worst, list.iter().filter(|(c, _)| checked(&p.checks, c).is_some()).count())
}

#[tokio::test]
async fn long_pass_keeps_known_fresh() {
    let p = route_common::parts().await;
    for (n, v) in [("tax.max_age_s", MAX_AGE), ("tax.recheck_interval_s", 3600)] {
        p.ctx.settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
    let (worst, measured) = simulate(&p).await;
    assert!(worst <= MAX_AGE, "замер старше tax.max_age_s: {worst} с");
    // Узел за 3600 с успевает ≈ 229 проб: они держатся свежими (новые монеты ждут — предел темпа узла, docs/TASKS.md).
    assert!(measured as i64 >= 3600 * 1000 / STEP_MS, "измерено {measured}");
}

#[tokio::test]
async fn without_age_rule_pass_expires() {
    let p = route_common::parts().await;
    let (worst, _) = simulate(&p).await;
    assert!(worst > MAX_AGE, "без перепроверки по сроку проход 8 524 с даёт замер старше 7200 с: {worst}");
}
