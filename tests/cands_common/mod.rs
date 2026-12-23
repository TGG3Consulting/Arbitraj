//! Файл: tests/cands_common/mod.rs
//! Что делает: читает запись сервера Т11 (t159): pools.json (пачки Multicall3 aggregate3 на одном блоке) и input.json
//! (вход без сумм) → окружение адаптера с пулами V2 и V3. Формат — шапка tests/t159_candidates_t11.rs.
//! Кто вызывает: tests/t159_candidates_t11.rs.
//! От чего зависит: tests/route_common (окружение), tests/upper_common (Pair).

mod raw;

use std::collections::HashMap;
use std::path::Path;

use alloy_primitives::Address;
use arb::core::types::{Asset, CheckState, CoinCheck, VenueId};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use chrono::Utc;
use raw::{answers, entry};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::route_common;
use crate::upper_common::{self, Pair, zero};

fn json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Окружение кандидата. Возвращает: части, пару, объёмы и сколько пулов взято / пропущено.
pub async fn load(dir: &Path) -> (Parts, Pair, Vec<Decimal>, (usize, usize)) {
    let (raw, input) = (json(&dir.join("pools.json")), json(&dir.join("input.json")));
    let base = route_common::parts().await;
    let (v2, v3) = (
        base.registry
            .get(&arb::core::types::PoolRef::Contract(
                route_common::WBNB_USDT_V2,
            ))
            .unwrap(),
        base.registry
            .get(&arb::core::types::PoolRef::Contract(
                route_common::CAKE_USDT_UNI,
            ))
            .unwrap(),
    );
    let p = Parts::new(route_common::ctx().await);
    let dec: HashMap<Address, u8> = input["decimals"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            (
                k.parse().unwrap(),
                u8::try_from(v.as_u64().unwrap()).unwrap(),
            )
        })
        .collect();
    for (t, n) in &dec {
        p.tokens.remember_decimals(*t, *n);
    }
    let (coin, cash) = (addr(&input["coin"]), addr(&input["cash"]));
    let asset = |t: &str, a| Asset {
        chain: None,
        ticker: t.into(),
        contract: Some(a),
    };
    p.tokens.set(&[asset("USDT", cash), asset("CAKE", coin)]);
    let mids: Vec<Mid> = input["mids"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, m)| Mid {
            address: addr(m),
            ticker: format!("M{i}"),
        })
        .collect();
    let all = mids
        .iter()
        .map(|m| asset(&m.ticker, m.address))
        .chain([asset("CAKE", coin)]);
    for a in all {
        p.checks.set_coin(CoinCheck {
            venue: VenueId("bsc_dex".into()),
            asset: a,
            taxes: CheckState::Known(zero()),
            source: "тест".into(),
            checked_at: Some(Utc::now()),
            wait: None,
        });
    }
    p.mids.set(mids);
    let rows = input["v2_fee_pips"].as_object().unwrap().iter();
    let fees: HashMap<Address, u32> = rows
        .map(|(k, v)| (k.parse().unwrap(), v.as_u64().unwrap() as u32))
        .collect();
    let (mut took, mut left) = (0, 0);
    for (pool, a) in answers(&raw["raw"]) {
        let fee = fees.get(&pool).copied();
        let like = if fee.is_some() { &v2 } else { &v3 };
        let Some(e) = entry(like, pool, &a, fee) else {
            left += 1;
            continue;
        };
        took += 1;
        let r = e.pool.reference.clone();
        p.registry.put(e);
        p.checks.update_pool(&r, |f| {
            (f.gas_buy, f.gas_sell) = (Some(120_000), Some(120_000));
            (f.quoter.buy, f.quoter.sell) = (Some(Ok(())), Some(Ok(())));
            f.taxes = Some(route_common::clean_taxes());
        });
    }
    let sizes = input["sizes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| upper_common::d(s.as_str().unwrap()))
        .collect();
    let pair = Pair {
        coin: (coin, dec[&coin]),
        cash: (cash, dec[&cash]),
    };
    (p, pair, sizes, (took, left))
}
