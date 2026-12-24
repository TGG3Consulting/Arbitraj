//! Файл: tests/size_quote_memory_642/order.rs
//! Что делает: решение 642 — два счёта одной точки подбора: доля глубины и котировка (часть tests/size_quote_memory_642.rs,
//! вынесено по размеру). На продаже доля глубины (больший объём) идёт раньше котировки — core/costs_exit.rs; оба входа
//! начинаются одинаково (size_memory/entry.rs give), поэтому сцена повторяет их одной функцией point.
//! - между счётами сменился газ, налог или сверка пула: второй считается по прежним фактам короба и не запоминается;
//! - короб наполнен без опоры (страховка bases.rs) — подбор ничего не запоминает.
//!
//! Кто вызывает: tests/size_quote_memory_642.rs.
//! От чего зависит: scene.rs, tests/route_common.

use rust_decimal::Decimal;

use arb::core::types::{PoolRef, Side};
use arb::gateway::calc_share;
use arb::venues::bsc_dex::check::state::{PoolFacts, PoolTaxes};
use arb::venues::bsc_dex::parts::Parts;

use crate::route_common::{CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS};
use crate::scene::{CALM, plain, point, scene, share, warm};

type Change = fn(&mut PoolFacts);

const CHANGES: [(&str, Change); 3] = [
    ("газ", |f| f.gas_sell = Some(900_000)),
    ("налог", |f| {
        f.taxes = Some(PoolTaxes {
            one_share_only: false,
            buy_pct: Decimal::ZERO,
            sell_pct: Some(Decimal::ONE),
            transfer_pct: Decimal::ZERO,
        })
    }),
    ("сверка", |f| {
        f.quoter.sell = Some(Err("не сошлось".into()))
    }),
];

fn turn(p: &Parts, change: Change) {
    for pool in [CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS] {
        p.checks.update_pool(&PoolRef::Contract(pool), change);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fact_changed_between_depth_and_quote_is_not_kept() {
    for (what, change) in CHANGES {
        for (first, second) in [("1000", "100"), ("100", "1000")] {
            let at = format!("{what}: {first}, затем {second}");
            let (p, _turn) = scene("classic", "on").await;
            let q = p.quoting();
            warm(&q, Side::Sell, "10").await;
            let one = share();
            let begun = point(&q, Side::Sell, first, &one, &CALM).await;
            assert!(!begun.1, "{at}: первый счёт наполняет короб");
            turn(&p, change);
            let (inside, hit) = point(&q, Side::Sell, second, &one, &CALM).await;
            let fresh = plain(&q, Side::Sell, second).await;
            assert!(!hit, "{at}");
            assert_ne!(
                inside, fresh,
                "{at}: короб отвечает по прежним фактам — иначе тест ничего не проверяет"
            );
            let next = point(&q, Side::Sell, second, &share(), &CALM).await;
            assert_eq!(
                next,
                (fresh, false),
                "{at}: следующий подбор считает заново"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn box_filled_before_the_first_stamp_keeps_nothing() {
    for change in [Some(CHANGES[0].1), None] {
        let (p, _turn) = scene("classic", "on").await;
        let q = p.quoting();
        warm(&q, Side::Sell, "10").await;
        let one = share();
        // Счёт общим путём под коробом подбора: опоры нет, допуск уже в коробе.
        calc_share::scope(one.clone(), plain(&q, Side::Sell, "100")).await;
        if let Some(change) = change {
            turn(&p, change);
        }
        let (inside, _) = point(&q, Side::Sell, "1000", &one, &CALM).await;
        let fresh = plain(&q, Side::Sell, "1000").await;
        assert_eq!(inside != fresh, change.is_some(), "факты короба прежние");
        let next = point(&q, Side::Sell, "1000", &share(), &CALM).await;
        assert_eq!(next, (fresh, false), "подбор без опоры не запомнен");
    }
}
