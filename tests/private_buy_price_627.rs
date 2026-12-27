//! Файл: tests/private_buy_price_627.rs
//! Что делает: решение 627 — минимум выхода закрытой покупки Ethereum (closed/price.rs) на записи BELDEX. Проверяет: не
//! настроено или другая сеть — минимумы прежние до единицы (граница 591 в Ethereum без порога закрытой покупки не действует); настроено — ниже прежних, а прибыль на них не ниже своего порога;
//! порог, который прежний минимум уже держит, ничего не меняет; промежуточный шаг ослаблен вместе с последним; готовых
//! строителей нет — покупки нет (решение 670).
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_price_common, private_buy_common. Настройки: числа сцены.

mod buy_bound_common;
mod private_buy_common;
mod private_buy_price_common;
mod route_common;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::buy_bound::bound;
use arb::core::types::TradeRequest;
use arb::gateway::errors::ErrorCode;
use arb::gateway::buy_bound::{self, Model};
use arb::gateway::tip_budget;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::path;
use arb::venues::bsc_dex::exec::executor::sim;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::parts::Parts;
use buy_bound_common::{bounded, d, mark, model};
use private_buy_common::{BSC, Net, builders_on, builders_set, scene};
use private_buy_price_common::{Built, budget, build, built, mid_before, order, pools, venue};

const BASE: Net =
    Net { place: "base_dex", all: &["base_dex"], chain_id: 8453, chain: "base", gas_mode: "op_stack_eip1559", ticker: "ETH" };

async fn wide(env: &Env, usd: &str, pct: &str) {
    venue(env, "send.private_buy_min_usd", json!(usd)).await;
    venue(env, "send.private_buy_min_pct", json!(pct)).await;
}

/// Сборка одной доли с моделью `m`.
async fn built_with(env: &Env, p: &Parts, m: &Model) -> Built {
    let run = |r: TradeRequest| async move { Ok(build(env, p, &r, m, &[1])) };
    let trade = buy_bound::scope(mark(m), path::trade(&env.ctx, order(env, m), run));
    tip_budget::scope(Some(budget(m, None)), trade).await.unwrap()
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

/// Ethereum без send.private_buy_min_usd: границы 591 у закрытой покупки нет.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bound_without_the_private_floor_is_not_used() {
    let (p, m) = (pools().await, bounded());
    let (_w, env, _) = builders_on("price-floorless").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    let plain = built(&env, &p, &[1], None).await.unwrap();
    assert!(!plain.marked);
    assert_eq!(plain.worst, m.avg * d("1.005"));
    assert!(plain.worst < m.bound && plain.coins() >= m.qty * d("0.995"));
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
        let mid = mid_before((m.qty / Decimal::from(all)).round_dp(9));
        assert!(new.mid < mid && new.mid > U256::ZERO);
        let base = num::to_decimal(mid, 9).unwrap();
        let ratio = num::to_decimal(new.mid, 9).unwrap() / base - num::to_decimal(new.min[0], 9).unwrap() / base;
        assert!(ratio.abs() < d("0.00000001"), "{ratio}");
    }
    // 1,3 % от входа — 0,74 USDT: прежний минимум уже строже, чем порог сделки, и мягче этого порога — остаётся прежним.
    wide(&env, "0.3", "1.3").await;
    assert!((built(&env, &p, &[1], None).await.unwrap().coins() - old).abs() < d("0.00000001"));
}

/// Решение 735: вход почти равен пределу сделки — граница 591 упёрлась в деньги (+0,1 %), а минимум закрытой покупки всё равно ставит
/// прибыль, как при деньгах с запасом. exec.dex_buy_bound_max_pct не задана — минимум по деньгам, как раньше.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_money_of_the_deal_does_not_narrow_the_wide_minimum() {
    let p = pools().await;
    let (_w, env, _) = builders_on("price-purse").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    wide(&env, "0.3", "0").await;
    let free = built(&env, &p, &[1], None).await.unwrap();
    let plan = model(d("0.05"));
    let paid = plan.qty * plan.avg;
    let m = bound(plan, d("20"), paid * d("1.001")).unwrap();
    assert!(m.bound <= m.avg * d("1.001"));
    assert!(built_with(&env, &p, &m).await.coins() >= m.qty * d("0.995"));
    venue(&env, "exec.dex_buy_bound_max_pct", json!("20")).await;
    let new = built_with(&env, &p, &m).await;
    assert!(m.profit_at(new.coins(), paid).unwrap() >= d("0.3"));
    assert_eq!(new.min, free.min);
    // Решение 737: проба того же входа дала меньше монет — судит прибыль; вне закрытого пути — граница по деньгам, как раньше.
    let less = m.qty * d("0.99");
    assert!(m.profit_at(less, paid).unwrap() >= m.floor(paid).unwrap());
    let probe = |coins: Decimal| {
        let env = &env;
        let run = move |r: TradeRequest| async move { Ok(sim::fair(&env.ctx, &r, coins, paid).is_ok()) };
        buy_bound::scope(mark(&m), path::trade(&env.ctx, order(env, &m), run))
    };
    assert!(probe(less).await.unwrap());
    assert!(!probe(m.qty / d("2")).await.unwrap(), "прибыли нет");
    assert!(!probe(m.qty * d("0")).await.unwrap(), "монет нет");
    assert!(sim::fair(&env.ctx, &order(&env, &m), less, paid).is_err());
}

/// Порог задан, а строители выключены или у них нет предела невходов: покупка не собирается (решение 670).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_ready_builders_there_is_no_purchase() {
    let p = pools().await;
    let (_w, env, _) = builders_on("price-open").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    wide(&env, "0.3", "0").await;
    assert!(built(&env, &p, &[1], None).await.unwrap().marked);
    let at = Scope::Venue("eth_dex".into());
    env.ctx.settings.set("send.private_miss_max", at, None, "тест").await.unwrap();
    for step in ["нет предела невходов", "строители выключены"] {
        let e = built(&env, &p, &[1], None).await.expect_err(step);
        assert_eq!(e.code, ErrorCode::NotApplicable, "{step}: {}", e.message);
        builders_set(&env.ctx, "channel.enabled", false).await;
    }
}
