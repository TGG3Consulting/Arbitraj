//! Файл: tests/venue_tips_cycle_643.rs
//! Что делает: решение 643 — чаевые круга DEX ↔ DEX по матрице площадки (exec/{tip_cycle, tip_ladder}.rs). Проверяет: при
//! send.tip_mode = fixed — ступень от прибыли круга, пределы и порог dex_dex.min_profit_usd; при profit_share — матрица вместо
//! доли, итог круга долю не меняет, матрицу выключили — доля с прежнего значения; Ethereum без готовых строителей — чаевые прежние,
//! а круг с чаевыми для строителей без них не уходит.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::{closed, exec, quote}.
//! Настройки: числа сцены. Память доли — на процесс и площадку, поэтому сцена с долей одна.

mod private_buy_common;

use std::time::Duration;

use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::{Address, U256, hex};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Side, TipOutcome, TradeRequest};
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::{builders, cycle};
use arb::venues::bsc_dex::exec::cycle_gas::Bill;
use arb::venues::bsc_dex::exec::tip_cycle::{self, TipPlan};
use arb::venues::bsc_dex::exec::tip_state;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::cycle_rates::Rates;
use arb::venues::bsc_dex::send::tip_mode::{self, TipMode};
use private_buy_common::{BSC, Net, builders_on, channel_on, coin, posts, raw_of, scene, set};

const BASE: Net =
    Net { place: "base_dex", all: &["base_dex"], chain_id: 8453, chain: "base", gas_mode: "op_stack_eip1559", ticker: "ETH" };

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

async fn put(env: &Env, rows: &[(&str, Value)]) {
    for (n, v) in rows {
        set(&env.ctx, n, Scope::Venue(env.ctx.place.id.into()), v.clone()).await;
    }
}

/// 200 000 газа по базе 1 gwei — 0,0002 ETH; курс 3000. Чистая прибыль круга = `gain` − 0,6 USDT.
async fn choose(env: &Env, gain: &str) -> GatewayResult<(Bill, Option<TipPlan>)> {
    let bill = Bill::Type2 { units: 200_000, base: U256::from(1_000_000_000u64), tip: 0, extra: U256::ZERO };
    let r = Rates { base_usdt: Decimal::ONE, bnb_usdt: d("3000"), bnb_in_base: d("3000") };
    let q = Parts::new(env.ctx.clone()).quoting();
    tip_cycle::choose(&q, bill, (d("100") + d(gain), d("100")), &r, &[], None).await
}

/// Чаевые за газ в счёте круга и в плане отправки — одни и те же.
async fn tip(env: &Env, gain: &str) -> u128 {
    let (bill, plan) = choose(env, gain).await.unwrap_or_else(|e| panic!("{}", e.message));
    let Bill::Type2 { tip, .. } = bill else { panic!("{bill:?}") };
    assert!(plan.is_none_or(|p| p.tip == tip));
    tip
}

fn ladder(pct: &str) -> Value {
    json!([{"from": "0", "to": "5", "pct": "1"}, {"from": "5", "to": null, "pct": pct}])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fixed_mode_circle_pays_by_the_matrix() {
    let (_w, url, env, _) = scene(BASE, "tips643-base").await;
    channel_on(&env.ctx, &url, "base_public", "single", Some("base")).await;
    let on = |v: bool| [("send.tip_matrix_enabled", json!(v))];
    put(&env, &[("dex_dex.min_profit_usd", json!("1")), ("send.tip_matrix", ladder("10"))]).await;
    // Не включена — чаевые счёта не меняются (в сцене 0: их ставит отправка по режиму).
    assert_eq!((tip(&env, "9.6").await, choose(&env, "9.6").await.unwrap().1.is_none()), (0, true));
    put(&env, &on(true)).await;
    assert_eq!(tip(&env, "9.6").await, 100_000_000, "нет send.tip_cap_gwei — нижние");
    put(&env, &[("send.tip_cap_gwei", json!("100"))]).await;
    // Прибыль 9: 10 % = 0,9 USDT = 0,0003 ETH на 200 000 газа. Прибыль 3: 1 % = 0,03 USDT — меньше нижних.
    assert_eq!((tip(&env, "9.6").await, tip(&env, "3.6").await), (1_500_000_000, 100_000_000));
    put(&env, &[("send.tip_cap_gwei", json!("1"))]).await;
    assert_eq!(tip(&env, "9.6").await, 1_000_000_000, "предел за газ");
    // Порог 1 USDT: чаевые 7,2 его оставляют, 9 съели бы — матрица не платится, чаевые нижние, а не урезанные. Предел за газ
    // удержал бы порог сам — платится предел. Прибыль ниже порога — круга нет.
    put(&env, &[("send.tip_cap_gwei", json!("100")), ("send.tip_matrix", ladder("80"))]).await;
    assert_eq!(tip(&env, "9.6").await, 12_000_000_000);
    put(&env, &[("send.tip_matrix", ladder("100"))]).await;
    assert_eq!(tip(&env, "9.6").await, 100_000_000);
    put(&env, &[("send.tip_cap_gwei", json!("10"))]).await;
    assert_eq!(tip(&env, "9.6").await, 10_000_000_000);
    assert_eq!(choose(&env, "1.5").await.unwrap_err().code, ErrorCode::QuoteMismatch);
    put(&env, &on(false)).await;
    assert_eq!(tip(&env, "9.6").await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_share_waits_while_the_matrix_is_on() {
    let (w, env, nonces) = builders_on("tips643-share").await;
    put(&env, &[
        ("dex_dex.min_profit_usd", json!("1")), ("send.tip_mode", json!("profit_share")), ("send.tip_floor_gwei", json!("0.1")),
        ("send.tip_cap_gwei", json!("100")), ("send.tip_share_min_pct", json!("5")), ("send.tip_share_max_pct", json!("50")),
        ("send.tip_share_step_up_pct", json!("15")), ("send.tip_share_step_down_pct", json!("1")),
        ("send.tip_wins_to_step_down", json!(1)), ("send.tip_matrix", ladder("10")),
    ])
    .await;
    // Проигрыш по чаевым поднял долю с 5 до 20 %.
    let TipMode::ProfitShare(cfg) = tip_mode::read(&env.ctx).unwrap() else { panic!("режим") };
    tip_state::record(&env.ctx, &env.stats, &cfg, (1, TipOutcome::LostTip), None).await;
    let state = async || {
        let s = tip_state::view(&env.ctx).await.unwrap();
        (s.share_pct, s.wins, s.lost_tip)
    };
    let was = (Some(d("20")), 0, 1);
    assert_eq!((state().await, tip(&env, "9.6").await), (was, 3_000_000_000));

    put(&env, &[("send.tip_matrix_enabled", json!(true))]).await;
    let (_, plan) = choose(&env, "9.6").await.unwrap_or_else(|e| panic!("{}", e.message));
    let own = plan.as_ref().map(|p| (p.tip, p.closed));
    assert_eq!(own, Some((1_500_000_000, true)), "матрица вместо доли");
    // Круг вошёл строителю с этими чаевыми; победа долю не снижает и в счёт не идёт.
    let req = TradeRequest {
        venue: env.ctx.venue(), asset: coin(0x77), side: Side::Sell, qty: Decimal::ONE, worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: "круг643".into(), route: None, exit_position: false, remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    };
    let slot = nonces.acquire(&env.ctx).await.unwrap_or_else(|e| panic!("{}", e.message));
    let call = (Address::repeat_byte(0x42), vec![0xc1, 0xc1].into(), U256::ZERO);
    let run = cycle::send(&env, &slot, call.clone(), None, (own, None), &req);
    let res = tokio::time::timeout(Duration::from_secs(20), run).await.expect("итог круга не пришёл");
    assert!(res.is_ok(), "{:?}", res.err().map(|e| e.message));
    let raw = hex::decode(raw_of(&posts(&w, 5).await["eth_titan"])).unwrap();
    let tx = TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap();
    assert_eq!(tx.max_priority_fee_per_gas(), own.map(|t| t.0));
    tip_cycle::after(&env, plan, &res, None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(state().await, was);
    drop(slot);

    // Готовых строителей нет: матрица не действует, чаевые прежние (доля 20 %); круг не уйдёт никуда (решение 670).
    for b in &builders::ALL {
        set(&env.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(false)).await;
    }
    assert_eq!(tip(&env, "9.6").await, 3_000_000_000);
    // Чаевые выбраны при готовых строителях, а к отправке выключены все — круг не уходит никуда: ни по матрице, ни по доле. Отказ — до
    // выбора пути (closed/cycle.rs check).
    let slot = nonces.acquire(&env.ctx).await.unwrap_or_else(|e| panic!("{}", e.message));
    for tip in [1_500_000_000, 3_000_000_000] {
        let e = cycle::send(&env, &slot, call.clone(), None, (Some((tip, true)), None), &req).await.err().unwrap();
        assert!(e.code == ErrorCode::NotConfigured && e.message.contains("готового для кругов нет"), "{}", e.message);
    }
    drop(slot);
    assert_eq!(posts(&w, 5).await.len(), 5, "отправок не прибавилось");
    // Строители вернулись, матрицу выключили — доля с прежнего значения.
    for b in &builders::ALL {
        set(&env.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(true)).await;
    }
    assert_eq!(tip(&env, "9.6").await, 1_500_000_000);
    put(&env, &[("send.tip_matrix_enabled", json!(false))]).await;
    assert_eq!((tip(&env, "9.6").await, state().await), (3_000_000_000, was));
}

/// BSC: матрица площадки кругов не касается — счёт газа тот же.
#[tokio::test]
async fn bsc_circles_do_not_read_it() {
    let (_w, _, env, _) = scene(BSC, "tips643-bsc-circle").await;
    put(&env, &[("send.tip_matrix", ladder("10")), ("send.tip_matrix_enabled", json!(true)), ("send.tip_cap_gwei", json!("100"))]).await;
    let (bill, wei) = (Bill::Flat { units: 200_000, wei: U256::from(7) }, U256::from(7));
    let r = Rates { base_usdt: Decimal::ONE, bnb_usdt: d("600"), bnb_in_base: d("600") };
    let q = Parts::new(env.ctx.clone()).quoting();
    let (after, plan) = tip_cycle::choose(&q, bill, (d("110"), d("100")), &r, &[], None).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert!(plan.is_none() && matches!(after, Bill::Flat { units: 200_000, wei: x } if x == wei));
}
