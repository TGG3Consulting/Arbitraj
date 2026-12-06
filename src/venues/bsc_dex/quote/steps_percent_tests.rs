//! Регрессия steps::path_costs через costs::quote. Состояние пула CAKE/WBNB, комиссия
//! и объёмы штатной продажи — реальные ответы SquadSwap V3, блок BSC 133618816.
//! Граничные количества и налоги ниже — арифметические контрпримеры, не сделки.

use super::*;
use crate::core::types::{Asset, Pool, PoolRef, RouteMode, VenueId};
use crate::venues::bsc_dex::{
    math::swap_cl::Swapped,
    pools::families,
    quote::{costs, select::Usable},
    settings_epoch,
};
use serde_json::Value;

/// Слово ABI записанного ответа.
fn word(raw: &Value, i: usize) -> U256 {
    let hex = raw.as_str().unwrap().strip_prefix("0x").unwrap();
    U256::from_str_radix(&hex[i * 64..(i + 1) * 64], 16).unwrap()
}

/// Шаг пути в направлении записанной котировки точного входа.
fn recorded_path() -> Path {
    let data: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/squadswap_v3_2026-11-15/probe.json"
    ))
    .unwrap();
    let row = &data["pools"][0];
    let calls = &row["calls"];
    let fill = &row["quoter"][0];
    assert_eq!(fill["zeroForOne"], true);
    let family = families::make("squadswap-v3-bsc", "v3_fork_pancake").unwrap();
    let address = |key: &str| row[key].as_str().unwrap().parse::<Address>().unwrap();
    let (token_in, token_out) = (address("token0"), address("token1"));
    let block = data["block"].as_u64().unwrap();
    let tick = word(&calls["slot0"], 1).as_limbs()[0] as i32;
    let quote = &fill["quoterV2_defaultFee"];
    let swapped = Swapped {
        amount_in: fill["amountIn"].as_str().unwrap().parse().unwrap(),
        amount_out: word(quote, 0),
        complete: true,
    };
    let coins = num::to_decimal(swapped.amount_in, 18).unwrap();
    let usdt = num::to_decimal(swapped.amount_out, 18).unwrap();
    let entry = Entry {
        family,
        ticker: "CAKE".into(),
        coin: token_in,
        usdt: token_out,
        pool: Pool {
            venue: VenueId("bsc_dex".into()),
            family: family.id.into(),
            kind: family.kind,
            reference: PoolRef::Contract(address("pool")),
            token0: token_in,
            token1: token_out,
            fee_pips: Some(word(&calls["fee"], 0).to()),
            tick_spacing: Some(word(&calls["tickSpacing"], 0).to::<u32>() as i32),
            bin_step: None,
            hooks: None,
            state: PoolState::V3 {
                sqrt_price_x96: word(&calls["slot0"], 0),
                liquidity: word(&calls["liquidity"], 0).to(),
                tick,
            },
            block,
            received_at: chrono::Utc::now(),
        },
        key: None,
        ticks: None,
        bins: None,
        synced_block: block,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    };
    Path {
        coins,
        usdt,
        hops: vec![Hop {
            entry,
            swapped,
            token_in,
            token_out,
            pool_in: coins,
            pool_out: usdt,
            dec_in: 18,
            dec_out: 18,
            usable: Usable {
                gas: word(quote, 3).to(),
                hook_pct: Decimal::ZERO,
                tax_pct: Decimal::ZERO,
                one_share_only: false,
                hook: Default::default(),
            },
        }],
    }
}

/// Проходим реальное формирование полной котировки. Меняем только значение налога и его базу
/// для предельной проверки: промежуточный результат вне Decimal, конечные 50% представимы.
#[tokio::test]
async fn path_costs_percent_preserves_recorded_fee_and_rejects_only_final_overflow() {
    let ctx = settings_epoch::tests::ctx("path-percent").await;
    let mut path = recorded_path();
    let coin = path.hops[0].token_in;
    let mids = Mids::default();
    let names = Names {
        coin: (coin, "CAKE"),
        usdt: (path.hops[0].token_out, "WBNB"),
        mids: &mids,
        gas: "BNB",
    };
    let asset: Asset = serde_json::from_value(
        serde_json::json!({"ticker":"CAKE","chain":"bsc","bsc_contract":coin}),
    )
    .unwrap();
    let taxes = TokenTaxes {
        buy_pct: Decimal::ZERO,
        sell_pct: Decimal::ZERO,
        transfer_pct: Decimal::ZERO,
    };
    let calc = |p: &Path| {
        costs::quote(
            &ctx,
            &asset,
            Side::Sell,
            p.coins,
            std::slice::from_ref(p),
            RouteMode::Direct,
            &taxes,
            U256::ZERO,
            &names,
        )
    };
    let q = calc(&path).unwrap();
    assert_eq!(
        q.costs
            .iter()
            .find(|c| c.kind == CostKind::PoolFee)
            .unwrap()
            .amount,
        Decimal::new(1247, 7)
    );
    // Проверяем сохранение старого округления обычного, представимого произведения.
    path.hops[0].pool_out = Decimal::new(101, 28);
    path.hops[0].usable.hook_pct = Decimal::new(5, 1);
    let old = path.hops[0].pool_out * path.hops[0].usable.hook_pct / Decimal::ONE_HUNDRED;
    assert_eq!(
        calc(&path)
            .unwrap()
            .costs
            .iter()
            .find(|c| c.kind == CostKind::HookImpact)
            .unwrap()
            .amount,
        old
    );
    path.coins = Decimal::MAX;
    path.hops[0].usable.tax_pct = Decimal::from(50);
    assert!(
        path.coins
            .checked_mul(path.hops[0].usable.tax_pct)
            .is_none()
    );
    let q = calc(&path).unwrap();
    assert_eq!(
        q.costs
            .iter()
            .find(|c| c.kind == CostKind::SellTax)
            .unwrap()
            .amount,
        "39614081257132168796771975168".parse::<Decimal>().unwrap()
    );
    path.hops[0].usable.tax_pct = Decimal::from(101);
    assert_eq!(calc(&path).unwrap_err().code, ErrorCode::BadResponse);
}

/// Граница MAX, знак и округление ровно посередине в обе стороны.
#[test]
fn wide_percent_respects_decimal_boundary_and_ties() {
    let half = Decimal::from(50);
    assert_eq!(
        wide_percent(Decimal::MAX, Decimal::ONE_HUNDRED),
        Some(Decimal::MAX)
    );
    assert_eq!(
        wide_percent(Decimal::MIN, Decimal::ONE_HUNDRED),
        Some(Decimal::MIN)
    );
    assert_eq!(
        wide_percent(Decimal::MAX, -half),
        wide_percent(Decimal::MIN, half)
    );
    let n = Decimal::MAX - Decimal::TWO;
    assert_eq!(
        wide_percent(n, half),
        Some("39614081257132168796771975166".parse().unwrap())
    );
    assert_eq!(wide_percent(Decimal::MAX, Decimal::from(101)), None);
}
