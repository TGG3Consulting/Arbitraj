//! Файл: tests/private_buy_price_627.rs
//! Что делает: решение 627 — минимум выхода закрытой покупки Ethereum (closed/price.rs) на записи BELDEX. Проверяет: не
//! настроено или другая сеть — минимумы прежние до единицы (граница 591 в Ethereum без порога закрытой покупки не действует); настроено — ниже прежних, а прибыль на них не ниже своего порога;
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
use private_buy_common::{BSC, Net, builders_on, scene, set};
use private_buy_price_common::{built, mid_before, pools, venue};

const BASE: Net =
    Net { place: "base_dex", all: &["base_dex"], chain_id: 8453, chain: "base", gas_mode: "op_stack_eip1559", ticker: "ETH" };

async fn wide(env: &Env, usd: &str, pct: &str) {
    venue(env, "send.private_buy_min_usd", json!(usd)).await;
    venue(env, "send.private_buy_min_pct", json!(pct)).await;
}

async fn builders_off(env: &Env) {
    for b in &builders::ALL {
        set(&env.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(false)).await;
    }
}

/// BSC и Base: 591 как есть, даже когда настройки решения 627 заданы у площадки.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_networks_keep_the_bound_and_every_unit() {
    let (p, m) = (pools().await, bounded());
    for net in [BSC, BASE] {
        let (_w, _, env, _) = scene(net, &format!("price-{}", net.chain)).await;
        venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
        for weights in [&[1][..], &[1, 3]] {
            let old = built(&env, &p, weights, None).await.unwrap();
            // Прежний минимум: ожидаемое × (1 − 0,5 %), граница порога сделки ниже.
            assert!((old.coins() - m.qty * d("0.995")).abs() < d("0.00000001"), "{old:?}");
            assert!(old.marked && old.worst == m.bound);
            wide(&env, "0.3", "0").await;
            assert_eq!(old, built(&env, &p, weights, None).await.unwrap(), "{}", net.place);
            env.ctx.settings.set("send.private_buy_min_usd", Scope::Venue(net.place.into()), None, "тест").await.unwrap();
        }
    }
}

/// Ethereum без send.private_buy_min_usd: границы 591 нет ни в открытом канале, ни у строителей.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bound_without_the_private_floor_is_not_used() {
    let (p, m) = (pools().await, bounded());
    let (_w, env, _) = builders_on("price-floorless").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    let closed = built(&env, &p, &[1], None).await.unwrap();
    builders_off(&env).await;
    let open = built(&env, &p, &[1], None).await.unwrap();
    assert_eq!(closed, open);
    assert!(!open.marked);
    assert_eq!(open.worst, m.avg * d("1.005"));
    assert!(open.worst < m.bound && open.coins() >= m.qty * d("0.995"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wide_minimum_keeps_its_own_profit_floor() {
    let p = pools().await;
    let (_w, env, _) = builders_on("price-wide").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    wide(&env, "0.3", "0").await;
    let m = bounded();
    let old = m.qty * d("0.995");
    for weights in [&[1][..], &[1, 3]] {
        let new = built(&env, &p, weights, None).await.unwrap();
        assert!(new.marked && new.coins() < old, "{new:?}");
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
    assert!((built(&env, &p, &[1], None).await.unwrap().coins() - old).abs() < d("0.00000001"));
}

/// Порог задан, а строители выключены или у них нет предела невходов: в открытый канал — прежняя цена.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_ready_builders_the_price_bound_is_the_old_one() {
    let p = pools().await;
    let (_w, env, _) = builders_on("price-open").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    wide(&env, "0.3", "0").await;
    assert!(built(&env, &p, &[1], None).await.unwrap().marked);
    let at = Scope::Venue("eth_dex".into());
    env.ctx.settings.set("send.private_miss_max", at, None, "тест").await.unwrap();
    let limitless = built(&env, &p, &[1], None).await.unwrap();
    builders_off(&env).await;
    assert_eq!(limitless, built(&env, &p, &[1], None).await.unwrap());
    assert!(!limitless.marked);
    assert_eq!(limitless.worst, bounded().avg * d("1.005"));
}
