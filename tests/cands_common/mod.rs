//! Файл: tests/cands_common/mod.rs
//! Что делает: читает запись Т11 (t159): pools.json.gz (ответы узла на одном блоке) и input.json
//! (вход без сумм) → окружение адаптера с пулами V2 и V3. Формат — шапка tests/t159_candidates_t11.rs.
//! Кто вызывает: tests/t159_candidates_t11.rs, tests/t159_bound_empty_632.rs,
//! tests/size_bounds_rules_644.rs, tests/split_exact_666.rs.
//! От чего зависит: tests/route_common (окружение), tests/upper_common (Pair).
#![allow(dead_code)]

pub mod graph;
mod raw;

use std::collections::HashMap;
use std::path::Path;

use alloy_primitives::Address;
use arb::core::types::{Asset, CheckState, CoinCheck, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::registry::Entry;
use chrono::Utc;
use raw::{answers, empty, entry};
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

/// Папки кандидатов записи по порядку.
pub fn records() -> Vec<std::path::PathBuf> {
    let nets = std::fs::read_dir("tests/data/t159_cands").expect("запись");
    let mut v: Vec<_> = nets
        .flat_map(|n| std::fs::read_dir(n.unwrap().path()).unwrap())
        .map(|d| d.unwrap().path())
        .collect();
    v.sort();
    v
}

/// Кандидат записи.
pub struct Cand {
    pub parts: Parts,
    pub pair: Pair,
    pub sizes: Vec<Decimal>,
    /// Непустых пулов в реестре.
    pub took: usize,
    /// Пустые пулы записи (raw.rs empty) — тоже в реестре.
    pub empty: Vec<Entry>,
    /// Что в запись не вошло: причина → сколько пулов.
    pub left: Value,
}

/// Пул в реестр с проверками, при которых он допущен к котировке. Ошибок нет.
pub fn put(p: &Parts, e: Entry) {
    let r = e.pool.reference.clone();
    p.registry.put(e);
    p.checks.update_pool(&r, |f| {
        (f.gas_buy, f.gas_sell) = (Some(120_000), Some(120_000));
        (f.quoter.buy, f.quoter.sell) = (Some(Ok(())), Some(Ok(())));
        f.taxes = Some(route_common::clean_taxes());
    });
}

/// Окружение кандидата из папки записи. Паника — запись битая.
pub async fn load(dir: &Path) -> Cand {
    let gz = std::fs::File::open(dir.join("pools.json.gz")).unwrap();
    let raw: Value = serde_json::from_reader(flate2::read::GzDecoder::new(gz)).unwrap();
    let input = json(&dir.join("input.json"));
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
    // Верх строится для маршрутов до двух обменов; умному режиму нужны адреса роутера (как bsc_dex_bound_tangent_602.rs).
    let router = "0x0000000000000000000000000000000000000099";
    for (n, v) in [
        ("smart.universal_router", Value::from(router)),
        ("smart.permit2", Value::from(router)),
        ("dex.route_max_hops", Value::from(2)),
    ] {
        let at = Scope::Venue("bsc_dex".into());
        p.ctx.settings.set(n, at, Some(v), "тест").await.unwrap();
    }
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
    let (mut took, mut dead) = (0, vec![]);
    for (pool, a) in answers(&raw["calls"]) {
        let fee = fees.get(&pool).copied();
        let like = if fee.is_some() { &v2 } else { &v3 };
        let e = entry(like, pool, &a, fee, (coin, cash)).expect("пул записи прочитан весь");
        if empty(&e) {
            dead.push(e.clone());
        } else {
            took += 1;
        }
        put(&p, e);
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
    Cand {
        parts: p,
        pair,
        sizes,
        took,
        empty: dead,
        left: raw["left"].clone(),
    }
}
