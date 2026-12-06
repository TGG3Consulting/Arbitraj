use std::hint::black_box;
use std::sync::Mutex;
use std::time::Instant;

use arb::core::reserve::keep_of;
use arb::core::reserve_check::{Input, SigmaCheck, of};
use arb::core::types::{Asset, Direction, Side, VenueId};
use arb::core::vol::Volatility;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use chrono::{DateTime, Duration, Utc};
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::broadcast;

fn compute(
    mut series: Volatility,
    settings: &Store,
    direction: &Direction,
    at: DateTime<Utc>,
) -> SigmaCheck {
    let travel_s = Decimal::new(959636, 4);
    let sigma = Decimal::new(891475, 9);
    let mut check = of(&mut series, settings, direction, sigma, travel_s, at);
    check.keep_t = check
        .sigma_t_plan
        .and_then(|value| keep_of(Decimal::new(36, 1), value, travel_s));
    check
}

fn summary(mut samples: Vec<u128>) -> serde_json::Value {
    samples.sort_unstable();
    let at = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1];
    json!({"p50_ns":at(50),"p95_ns":at(95),"p99_ns":at(99)})
}

#[tokio::test]
async fn benchmark_sigma_check() {
    let dir = std::env::temp_dir().join(format!("arb-sigma-check-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("settings.sqlite")).unwrap();
    let (settings_tx, _) = broadcast::channel(16);
    let (journal_tx, _) = broadcast::channel(16);
    let settings = Store::load(db.clone(), settings_tx, Journal::new(db, journal_tx))
        .await
        .unwrap();
    let window = 120u64;
    settings
        .set(
            "profit.sigma_window_min",
            Scope::Global,
            Some(json!(window)),
            "bench",
        )
        .await
        .unwrap();
    let direction = Direction {
        asset: Asset {
            ticker: "BENCH".into(),
            chain: None,
            contract: None,
        },
        buy_on: VenueId("bsc_dex".into()),
        sell_on: VenueId("gate".into()),
    };
    let now = DateTime::from_timestamp(1_796_318_660, 0).unwrap();

    for steps in [256i64, 1074, 8192] {
        let mut series = Volatility::default();
        for i in 0..=steps {
            let price = Decimal::new(1500 + ((i * 13 + i / 16) % 37), 6);
            let at = now - Duration::milliseconds((steps - i) * 750);
            series.sample(
                &direction.sell_on,
                &direction.asset,
                Side::Sell,
                &direction.buy_on,
                price,
                at,
                Some(window),
            );
        }
        let shared = Mutex::new(series);
        let copy = || {
            shared.lock().unwrap().copy_of(
                &direction.sell_on,
                &direction.asset,
                Side::Sell,
                &direction.buy_on,
            )
        };
        let expected = compute(copy(), &settings, &direction, now);
        assert_eq!(expected.horizon.as_ref().unwrap().steps as i64, steps);
        let mut copy_times = Vec::new();
        let mut compute_times = Vec::new();
        let mut sync_times = Vec::new();
        for run in 0..400 {
            let start = Instant::now();
            let snapshot = copy();
            let copied = Instant::now();
            black_box(compute(snapshot, &settings, &direction, now));
            let end = Instant::now();
            if run >= 50 {
                copy_times.push((copied - start).as_nanos());
                compute_times.push((end - copied).as_nanos());
                sync_times.push((end - start).as_nanos());
            }
        }
        let mut capture_times = Vec::with_capacity(350);
        for run in 0..400 {
            let start = Instant::now();
            let frozen = Input::freeze(
                copy(),
                &settings,
                &direction,
                now,
                Decimal::new(891475, 9),
                Decimal::new(959636, 4),
                Decimal::new(36, 1),
            );
            let elapsed = start.elapsed();
            black_box(frozen);
            if run >= 50 {
                capture_times.push(elapsed.as_nanos());
            }
        }
        let frozen = Input::freeze(
            copy(),
            &settings,
            &direction,
            now,
            Decimal::new(891475, 9),
            Decimal::new(959636, 4),
            Decimal::new(36, 1),
        );
        shared.lock().unwrap().sample(
            &direction.sell_on,
            &direction.asset,
            Side::Sell,
            &direction.buy_on,
            Decimal::new(1990, 6),
            now + Duration::seconds(1),
            Some(window),
        );
        settings
            .set(
                "profit.sigma_window_min",
                Scope::Global,
                Some(json!(1)),
                "bench",
            )
            .await
            .unwrap();
        let actual = tokio::task::spawn_blocking(move || frozen.calculate())
            .await
            .unwrap();
        assert_eq!(actual.keep_t, expected.keep_t);
        assert_eq!(
            serde_json::to_value(actual).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        settings
            .set(
                "profit.sigma_window_min",
                Scope::Global,
                Some(json!(window)),
                "bench",
            )
            .await
            .unwrap();
        println!(
            "SIGMA_BENCH {}",
            json!({
                "steps": steps, "samples": 350, "copy_uncontended": summary(copy_times),
                "frozen_input_uncontended": summary(capture_times),
                "compute": summary(compute_times), "sync_total": summary(sync_times),
                "frozen_snapshot_equal": true
            })
        );
    }
}
