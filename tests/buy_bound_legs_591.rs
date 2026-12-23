//! Файл: tests/buy_bound_legs_591.rs
//! Что делает: решение 591 в адаптере DEX — минимум выхода долей (exec/leg_min.rs), цена плана верификации и сверки
//! перечитанных пулов. Числа покупки — запись BELDEX 03.12.2026; пути и шаги (форма доли) — запись
//! CAKE 29.10.2026 (tests/route_common), монеты и USDT долей подставлены из BELDEX.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec::{leg_min, verify_gate, quoter_refetch_check}, tests/route_common, tests/buy_bound_common. Моков нет.

mod buy_bound_common;
mod route_common;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{DexRoute, PoolRef, RouteMode, Side, TokenTaxes, TradeRequest};
use arb::gateway::buy_bound::{Model, scope};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::chain::{self, Step};
use arb::venues::bsc_dex::exec::leg_min::set_leg_mins;
use arb::venues::bsc_dex::exec::{quoter_refetch_check, verify_gate};
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::path::Path;
use arb::venues::bsc_dex::quote::route_calc::Leg;
use arb::venues::bsc_dex::quote::{graph_legs, graph_seq, select};

use buy_bound_common::{bounded, d, mark, req};
use route_common::{USDT, WBNB, WBNB_USDT_V2};

const DECS: (u8, u8) = (9, 18);

async fn parts() -> Parts {
    let p = route_common::parts().await;
    for (n, v) in [
        ("exec.dex_slippage_pct", json!("0.5")),
        ("dex.quoter_max_diff_pct", json!("0.5")),
        ("dex.deadline_s", json!(60)),
    ] {
        let at = Scope::Venue("bsc_dex".into());
        p.ctx.settings.set(n, at, Some(v), "тест").await.unwrap();
    }
    p
}

/// Доли покупки BELDEX на входе `paid`: веса — как у исполнения (qty × вес, последняя — остаток).
fn shares(p: &Parts, m: &Model, weights: &[&str], paid: Decimal) -> Vec<(Path, Decimal)> {
    let q = p.quoting();
    let e = q.reg.get(&PoolRef::Contract(WBNB_USDT_V2)).unwrap();
    let side = graph_legs::hop_side(&e, USDT).unwrap();
    let leg = Leg {
        usable: select::usable(&q, &e, side, 18).unwrap(),
        entry: e,
        token_in: USDT,
        token_out: WBNB,
        dec_in: 18,
        dec_out: 18,
    };
    let free = TokenTaxes {
        buy_pct: Decimal::ZERO,
        sell_pct: Decimal::ZERO,
        transfer_pct: Decimal::ZERO,
    };
    let one = [(std::slice::from_ref(&leg), Decimal::ONE)];
    let form = graph_seq::eval(&q.ctx, &one, Side::Buy, &free)
        .unwrap()
        .remove(0);
    let total: Decimal = weights.iter().map(|w| d(w)).sum();
    let (mut left, mut cash) = (m.qty, paid);
    let last = weights.len() - 1;
    let split = |i: usize, w: &str, all: Decimal, left: Decimal| match i == last {
        true => left,
        false => all * d(w) / total,
    };
    let each = weights.iter().enumerate().map(|(i, w)| {
        let coins = split(i, w, m.qty, left);
        let usdt = split(i, w, paid, cash).round_dp(18);
        (left, cash) = (left - coins, cash - usdt);
        let hops = form.hops.clone();
        (Path { hops, coins, usdt }, coins)
    });
    each.collect()
}

fn mins(p: &Parts, r: &TradeRequest, paths: &[(Path, Decimal)]) -> Result<Vec<U256>, GatewayError> {
    let mut legs: Vec<Vec<Step>> = paths
        .iter()
        .map(|(x, q)| chain::steps(&p.ctx, r, x, *q, DECS).unwrap())
        .collect();
    let each = paths.iter().map(|(x, q)| (x, *q));
    set_leg_mins(&p.ctx, r, each, &mut legs, None, DECS)?;
    Ok(legs
        .iter()
        .map(|l| l.last().unwrap().order.min_out)
        .collect())
}

fn sum(v: &[U256]) -> U256 {
    v.iter().fold(U256::ZERO, |a, x| a + *x)
}

/// В9: вход — в последнем шаге пары перед границей, минимум равен всему объёму. Доли, округлённые вниз, в сумме меньше
/// объёма: без округления вверх годная покупка отклонялась бы.
#[tokio::test]
async fn a_split_buy_in_the_last_lot_is_not_refused() {
    let (p, m) = (parts().await, bounded());
    let r = req(Side::Buy, &m);
    let paid = m.qty * m.bound - d("0.003");
    assert_eq!(m.q_min(paid), Some(m.qty));
    let whole = num::to_units(m.qty, 9).unwrap();
    for weights in [&["1"][..], &["1", "2"], &["1", "3", "3"]] {
        let paths = shares(&p, &m, weights, paid);
        let down = |x: &(Path, Decimal)| num::to_units(x.0.coins, 9).unwrap();
        let floor: Vec<U256> = paths.iter().map(down).collect();
        assert_eq!(sum(&floor) < whole, weights.len() > 1, "{weights:?}");
        let got = scope(mark(&m), async { mins(&p, &r, &paths) })
            .await
            .unwrap();
        assert!(sum(&got) >= whole, "{weights:?}: {got:?}");
        for (min, low) in got.iter().zip(&floor) {
            assert!(*min <= *low + U256::ONE, "минимум доли выше её ожидаемого");
        }
    }
}

#[tokio::test]
async fn the_minimum_rises_only_with_the_mark() {
    let (p, m) = (parts().await, bounded());
    let r = req(Side::Buy, &m);
    let paths = shares(&p, &m, &["1"], m.qty * m.avg * d("1.01"));
    let old = mins(&p, &r, &paths).unwrap();
    assert_eq!(
        old,
        scope(None, async { mins(&p, &r, &paths) }).await.unwrap()
    );
    let got = scope(mark(&m), async { mins(&p, &r, &paths) })
        .await
        .unwrap();
    assert_eq!(got, [U256::from(869_500_000_000u64)]);
    assert!(old[0] < got[0] && old[0] > U256::from(869_337_000_000u64));
}

#[tokio::test]
async fn a_minimum_above_the_expected_output_is_a_moved_price() {
    let (p, m) = (parts().await, bounded());
    let r = req(Side::Buy, &m);
    let paths = shares(&p, &m, &["1"], m.qty * m.bound + d("0.01"));
    let e = scope(mark(&m), async { mins(&p, &r, &paths) })
        .await
        .unwrap_err();
    assert!(e.price_moved && e.code == ErrorCode::QuoteMismatch, "{e:?}");
    let e = mins(&p, &r, &paths).unwrap_err();
    assert!(
        !e.price_moved && e.code == ErrorCode::QuoteMismatch,
        "{e:?}"
    );
}

#[tokio::test]
async fn the_plan_price_is_exact_and_a_stale_plan_is_replanned() {
    let (p, m) = (parts().await, bounded());
    let r = req(Side::Buy, &m);
    let route = DexRoute {
        mode: RouteMode::Graph,
        legs: Vec::new(),
        block: 1,
        gas_units: 0,
        executable: true,
        exec_note: None,
    };
    let price = || {
        verify_gate::plan_quote(&p.ctx, &r, &route, d("0.5"))
            .unwrap()
            .avg_price
    };
    assert_eq!(price(), m.bound / d("1.005"));
    // Цена на 0.7 % выше плана при допуске квотера 0.5 %.
    let gap = || quoter_refetch_check::plan_gap(&p.ctx, &r, m.qty, m.qty * m.avg * d("1.007"));
    scope(mark(&m), async {
        assert_eq!(price(), m.avg);
        let e = gap().unwrap_err();
        assert!(e.price_moved && e.code == ErrorCode::QuoteMismatch, "{e:?}");
    })
    .await;
    // Без признака план восстановлен из границы — эта же цена ниже него.
    assert!(gap().is_ok());
}
