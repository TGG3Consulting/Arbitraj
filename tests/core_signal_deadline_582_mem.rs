//! Файл: tests/core_signal_deadline_582_mem.rs
//! Что делает: решение 582, часть D — память и план тика. quote_cache.put_at (Б7-3, Н24): итог котировки, отвязанной по
//! сроку прохода, не пишется при другом поколении пулов, при возрасте от начала больше срока и поверх записи с более
//! поздним моментом. T6: план тика (tick_plan.rs) отложенных не знает — с повтором Go, без повтора Done; отложенные
//! монеты (evaluate_order.rs) остаются до её прохода. Котировка — только носитель (память её полей не читает); монета —
//! WOO сделки 8792 19.12 (calcstop/facts.md). Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{quote_cache, evaluate_order, tick_plan, types}.

use std::time::Duration;

use arb::core::evaluate_order::{self as order, Why};
use arb::core::types::{Asset, Direction, VenueId};

fn v(id: &str) -> VenueId {
    VenueId(id.into())
}

fn coin() -> Asset {
    Asset { chain: None, ticker: "WOO".into(), contract: None }
}

fn dir() -> Direction {
    Direction { asset: coin(), buy_on: v("eth_dex"), sell_on: v("binance"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base }
}

/// Котировка — только носитель для памяти (память её полей не читает).
fn q() -> arb::core::types::Quote {
    arb::core::types::Quote {
        venue: v("eth_dex"),
        asset: coin(),
        side: arb::core::types::Side::Sell,
        qty: 1.into(),
        fillable_qty: 1.into(),
        avg_price: 1.into(),
        costs: vec![],
        route: None,
        signal_route: None,
        pick: None,
        at: chrono::Utc::now(),
        cash: arb::core::types::Cash::Base,
        raw: None,
    }
}

/// Б7-3, Н24: итог отвязанной котировки — в память только при том же поколении, возрасте от начала ≤ ttl и без
/// затирания записи с более поздним моментом.
#[test]
fn put_at_writes_only_same_inputs() {
    use arb::core::quote_cache::QuoteCache;
    use std::time::Instant as Std;
    let token = alloy_primitives::Address::repeat_byte(0x58);
    let key = (v("eth_dex"), token, false, arb::core::types::Cash::Base);
    let qty: rust_decimal::Decimal = 7.into();
    let ttl = Duration::from_secs(60);
    let mut c = QuoteCache::default();
    let gen0 = c.generation(&key.0, token);
    let started = Std::now();
    // Пулы сменились за время котировки — не пишется.
    c.bump(&key.0, token);
    c.put_at(key.clone(), qty, q(), gen0, ttl, started);
    assert!(c.get(&key, qty, gen0 + 1, ttl).is_none(), "другое поколение");
    // То же поколение — пишется с моментом начала.
    let gen1 = c.generation(&key.0, token);
    c.put_at(key.clone(), qty, q(), gen1, ttl, started);
    assert!(c.get(&key, qty, gen1, ttl).is_some(), "те же входы");
    // Возраст от начала больше срока — не пишется.
    let mut c2 = QuoteCache::default();
    c2.put_at(key.clone(), qty, q(), 0, Duration::ZERO, started - Duration::from_millis(1));
    assert!(c2.get(&key, qty, 0, ttl).is_none(), "старше срока от начала");
    // Запись с более поздним моментом не затирается более ранним началом.
    let mut c3 = QuoteCache::default();
    c3.put(key.clone(), qty, q(), 0, ttl);
    let mut older = q();
    older.pick = Some("ранняя".into());
    c3.put_at(key.clone(), qty, older, 0, ttl, started - Duration::from_secs(1));
    assert_eq!(c3.get(&key, qty, 0, ttl).and_then(|x| x.pick), None, "поздняя запись цела");
}

/// T6: план тика отложенных не знает — с повтором Go, без повтора Done; отложенные остаются до прохода монеты.
#[test]
fn tick_plan_with_deferred() {
    use arb::core::tick_plan::{Cfg, Next, Plan, Put};
    let owner = 582_006;
    order::store(owner, &coin(), vec![(dir(), Why::Cut)]);
    let mut plan = Plan::default();
    let now = std::time::Instant::now();
    let cfg = Cfg { min: None, pool_now: false, pool_min: None };
    assert!(matches!(plan.put(&coin(), [v("binance")].into(), None, false, now), Put::Spawn(_)));
    assert!(matches!(plan.put(&coin(), [v("mexc")].into(), None, false, now), Put::Queued));
    assert!(matches!(plan.next(&coin(), None, cfg, now), Next::Go(_)), "повтор — Go");
    assert_eq!(plan.next(&coin(), None, cfg, now), Next::Done, "без повтора — Done");
    assert_eq!(order::take(owner, &coin()), vec![(dir(), Why::Cut)], "отложенные ждут прохода монеты");
}
