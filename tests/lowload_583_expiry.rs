//! Файл: tests/lowload_583_expiry.rs
//! Что делает: решение 583, перепроверка критика 2 (Б4, 23.12) — истёкший факт с диска у пула, который не пробуется (DEX
//! выключена, вне предела пары, помеха), не гоняет пробу монеты по кругу. Настоящие шаги цикла налогов (Steps::step) и очередь
//! на записи маршрута CAKE routes_2026-10-29 (tests/route_common, настоящая SQLite): пул A пробуется после каждой выдачи
//! монеты (facts_record::gone), пул B — никогда. Проверки:
//! - монета выдана один раз на истечение факта B, сколько бы шагов ни прошло; второй истёкший пул — ещё один раз;
//! - пул B после снятия — как никогда не пробованный: газа, налогов и origin нет, select отказывает «газ не измерен» с обеих
//!   сторон, отбор кругов — «ждёт», в карте фактов с диска его нет; монета в ярусе 0 до свежей пробы.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check::{facts_*, recheck, tax_cycle_steps}, quote}.

mod route_common;

use chrono::{Duration, Utc};
use serde_json::json;

use arb::core::types::{PoolRef, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::facts_record;
use arb::venues::bsc_dex::check::facts_use::{self, Origin};
use arb::venues::bsc_dex::check::recheck::Queue;
use arb::venues::bsc_dex::check::tax_cycle_steps::Steps;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::{cycle_grade, select};

use route_common::{CAKE, CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS};

/// Факт пула с диска, срок которого вышел `ago` секунд назад (меньше нуля — ещё не вышел). Ошибок нет.
fn disk(p: &Parts, r: &PoolRef, ago: i64) {
    let expires = Utc::now() - Duration::seconds(ago);
    let at = expires - Duration::seconds(3600);
    p.checks.update_pool(r, |f| f.origin = Some(Origin::Disk { at, block: 1, expires }));
}

#[tokio::test]
async fn unprobed_expired_pool_asks_for_coin_once() {
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(facts_use::NAME, v, Some(json!(3600)), "тест").await.unwrap();
    let [a, b, c] = [CAKE_USDT_UNI, CAKE_USDT_PCS, CAKE_WBNB_PCS].map(PoolRef::Contract);
    let probed = p.registry.get(&a).unwrap();
    let all = vec![(CAKE, "CAKE".to_string())];
    let (mut steps, queue) = (Steps::start(&pp).await, Queue::default());
    steps.step(&pp, &queue, true, &all).await;
    queue.take();
    disk(&p, &b, 1);

    // 50 шагов: монета из очереди — проба пула A (свежий итог), пул B до пробы не доходит.
    let mut given = 0;
    for i in 0..50 {
        steps.step(&pp, &queue, true, &all).await;
        if queue.take().0.contains(&CAKE) {
            given += 1;
            assert!(p.checks.facts().stale(&CAKE), "до свежей пробы — ярус 0");
            facts_record::gone(&p.ctx, &p.checks, &probed, (false, "откат".into()), i);
        }
    }
    assert_eq!(given, 1, "один истёкший факт — одна проба монеты");

    // Пул B — как никогда не пробованный.
    let e = p.registry.get(&b).unwrap();
    let f = p.checks.pool_arc(&b);
    assert_eq!((f.gas_buy, f.gas_sell, f.gas_approve_buy, f.gas_approve_sell), (None, None, None, None));
    assert_eq!((f.taxes.is_none(), f.wrap_gas.is_none(), f.origin), (true, true, None));
    assert!(p.checks.facts().fact(&b).is_none());
    for side in [Side::Buy, Side::Sell] {
        let why = select::usable(&p.quoting(), &e, side, 18).unwrap_err();
        assert_eq!(why, "газ обмена не измерен пробным обменом");
        assert_eq!(cycle_grade::grade(&p.ctx, &e, &f, side), Ok(cycle_grade::WAIT));
    }

    // Истёк факт ещё одного пула той же монеты — монета снова, и опять один раз; не истёкший не трогается.
    disk(&p, &c, 1);
    disk(&p, &b, -600);
    let mut given = 0;
    for _ in 0..5 {
        steps.step(&pp, &queue, true, &all).await;
        given += usize::from(queue.take().0.contains(&CAKE));
    }
    assert_eq!(given, 1);
    assert!(matches!(p.checks.pool_arc(&b).origin, Some(Origin::Disk { .. })), "в сроке — остаётся");
}
