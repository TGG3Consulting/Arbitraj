#[tokio::test]
async fn recorded_treble_profiles_require_their_own_router_roles() {
    use crate::venues::bsc_dex::{
        hashflow::recovery_tests::{directory, parts},
        pools::{base_plugin_v1, families, per_block},
    };
    use flate2::read::GzDecoder;
    use serde_json::Value;

    let dir = directory("treble-profile-roles", 8453);
    let p = parts(&dir, 8453, alloy_primitives::Address::ZERO).await;
    let profiles: Vec<Value> =
        serde_json::from_str(include_str!("../../../../config/first_run_dex.json")).unwrap();
    for (archive, spot) in [
        (
            include_bytes!(
                "../../../../tests/data/first_run_dex_2026-11-26/base_algebra_treble-spot.json.gz"
            )
            .as_slice(),
            true,
        ),
        (
            include_bytes!(
                "../../../../tests/data/first_run_dex_2026-11-26/base_algebra_treble-v4.json.gz"
            )
            .as_slice(),
            false,
        ),
    ] {
        let data: Value = serde_json::from_reader(GzDecoder::new(archive)).unwrap();
        let id = data["id"].as_str().unwrap();
        let profile = &profiles
            .iter()
            .find(|r| r["id"] == id && r["chain_id"] == data["chain_id"])
            .unwrap()["settings"];
        let family = families::make(id, profile["dex.kind"].as_str().unwrap()).unwrap();
        assert_eq!(family.variant.treble_spot(), spot);
        assert_eq!(family.variant.exact_router(), spot);
        assert_eq!(family.variant.algebra_router(), spot);
        assert_eq!(
            families::required(&p.ctx, family).contains(&"dex.algebra_pool_deployer"),
            spot
        );
        if spot {
            assert_eq!(
                profile["dex.algebra_pool_deployer"],
                data["roles"]["deployer"]["address"]
            );
        }
        assert!(per_block::needs(family));
        assert_eq!(
            u64::from(base_plugin_v1::flags(family.variant)),
            data["global_state"][3].as_u64().unwrap()
        );
    }
}

/// Т1: обмены через официальный роутер записи (cases[].official) прошли по комиссии fee() = getCurrentFee() плагина, а
/// не по lastFee из globalState; ворота роутера сверяют свежую fee() с комиссией состояния котировки. Прежде сверка шла
/// с Pool.fee_pips, а у Algebra он пуст (load_algebra_integral.rs) — отказ был у каждой сделки.
#[test]
fn recorded_router_trades_pass_the_fee_gate() {
    use crate::core::types::PoolState;
    use alloy_primitives::U256;
    use flate2::read::GzDecoder;
    use serde_json::Value;

    let bytes = include_bytes!(
        "../../../../tests/data/first_run_dex_2026-11-26/base_algebra_treble-spot.json.gz"
    );
    let book: Value = serde_json::from_reader(GzDecoder::new(bytes.as_slice())).unwrap();
    let word = &book["reads"]["getCurrentFee()"].as_str().unwrap()[2..];
    let fee = u16::from_str_radix(&word[60..], 16).unwrap();
    let global = book["global_state"].as_array().unwrap();
    let last_fee = u16::try_from(global[2].as_u64().unwrap()).unwrap();
    assert_ne!(fee, last_fee);
    let sqrt: U256 = global[0].to_string().parse().unwrap();
    // Малый обмен token0 → token1 внутри одного диапазона: выход = вход × (1 − комиссия) × цена.
    let out = |amount: U256, fee: u16| {
        let net = amount * U256::from(1_000_000 - u32::from(fee)) / U256::from(1_000_000u32);
        (net * sqrt * sqrt) >> 192usize
    };
    for case in book["cases"].as_array().unwrap() {
        let official = &case["official"];
        let amount: U256 = official["amount"].as_str().unwrap().parse().unwrap();
        let bought: U256 = official["bought"].as_str().unwrap().parse().unwrap();
        assert_eq!(out(amount, fee), bought);
        assert_ne!(out(amount, last_fee), bought);
    }
    let state = PoolState::Algebra {
        sqrt_price_x96: sqrt,
        tick: i32::try_from(global[1].as_i64().unwrap()).unwrap(),
        liquidity: book["liquidity"].as_str().unwrap().parse().unwrap(),
        fee: fee.into(),
        fee_otz: None,
    };
    assert!(super::quoted(&state, fee));
    assert!(!super::quoted(&state, last_fee));
}
