//! Файл: tests/private_buy_price_627.rs
//! Что делает: решение 627 — минимум выхода закрытой покупки Ethereum (closed/price.rs) на записи BELDEX. Проверяет: не
//! настроено или другая сеть — минимумы прежние до единицы; настроено — ниже прежних, а прибыль на них не ниже своего порога;
//! порог, который прежний минимум уже держит, ничего не меняет; промежуточный шаг ослаблен вместе с последним; закрытого
//! пути нет — цена прежняя, без границы 591.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_price_common, private_buy_common. Настройки: числа сцены.

mod buy_bound_common;
mod private_buy_common;
mod private_buy_price_common;
mod route_common;

use alloy_primitives::U256;
use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::num;
use buy_bound_common::{bounded, d};
use private_buy_common::{BSC, builders_on, scene, set};
use private_buy_price_common::{built, mid_before, pools, venue};

async fn wide(env: &Env, usd: &str, pct: &str) {
    venue(env, "send.private_buy_min_usd", json!(usd)).await;
    venue(env, "send.private_buy_min_pct", json!(pct)).await;
}

async fn builders_off(env: &Env) {
    for b in &builders::ALL {
        set(&env.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(false)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unconfigured_and_other_networks_keep_every_unit() {
    let p = pools().await;
    let (_w, eth, _) = builders_on("price-same").await;
    let (_b, _, bsc, _) = scene(BSC, "price-bsc").await;
    for e in [&eth, &bsc] {
        venue(e, "exec.dex_slippage_pct", json!("0.5")).await;
    }
    // У BSC все настройки решения 627 заданы — и ничего не меняют.
    wide(&bsc, "0.3", "0").await;
    for (n, v) in [("send.buy_tip_share_pct", "10"), ("send.buy_tip_max_usd", "0.1"), ("send.tip_cap_gwei", "3")] {
        venue(&bsc, n, json!(v)).await;
    }
    for weights in [&[1][..], &[1, 3]] {
        let old = built(&eth, &p, weights, Some("3000")).await.unwrap();
        // Прежний минимум: ожидаемое × (1 − 0,5 %), граница порога сделки ниже.
        let expected = bounded().qty * d("0.995");
        assert!((old.coins() - expected).abs() < d("0.00000001"), "{old:?}");
        assert!(old.marked && old.worst == bounded().bound);
        assert_eq!(old, built(&bsc, &p, weights, Some("3000")).await.unwrap());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wide_minimum_keeps_its_own_profit_floor() {
    let p = pools().await;
    let (_w, env, _) = builders_on("price-wide").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    let old = built(&env, &p, &[1], None).await.unwrap();
    wide(&env, "0.3", "0").await;
    let m = bounded();
    for weights in [&[1][..], &[1, 3]] {
        let new = built(&env, &p, weights, None).await.unwrap();
        assert!(new.coins() < old.coins(), "{new:?}");
        let paid = m.qty * m.avg;
        assert!(m.profit_at(new.coins(), paid).unwrap() >= d("0.3"));
        // На один шаг продажи меньше — порог уже не держится: минимум не строже нужного.
        assert!(m.profit_at(new.coins() - d("0.2"), paid).unwrap() < d("0.3"));
        // Первый шаг ослаблен во столько же раз и не больше.
        let all: u32 = weights.iter().sum();
        let mid = mid_before((m.qty / rust_decimal::Decimal::from(all)).round_dp(9));
        assert!(new.mid < mid && new.mid > U256::ZERO);
        let base = num::to_decimal(mid, 9).unwrap();
        let ratio = num::to_decimal(new.mid, 9).unwrap() / base - num::to_decimal(new.min[0], 9).unwrap() / base;
        assert!(ratio.abs() < d("0.00000001"), "{ratio}");
    }
    // 1,3 % от входа — 0,74 USDT: прежний минимум уже строже, чем порог сделки, и мягче этого порога — остаётся прежним.
    wide(&env, "0.3", "1.3").await;
    assert_eq!(built(&env, &p, &[1], None).await.unwrap(), old);
}

/// Строители выключились или не настроены, а граница 591 подобрана под них: в открытый канал — прежняя цена.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_builders_the_price_bound_is_the_old_one() {
    let p = pools().await;
    let (_w, env, _) = builders_on("price-open").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    builders_off(&env).await;
    let before = built(&env, &p, &[1], None).await.unwrap();
    assert!(before.marked && before.worst == bounded().bound);
    wide(&env, "0.3", "0").await;
    let now = built(&env, &p, &[1], None).await.unwrap();
    assert!(!now.marked);
    assert_eq!(now.worst, bounded().avg * d("1.005"));
    assert!(now.worst < before.worst);
}
