//! Файл: tests/universe_facts_common/mod.rs
//! Что делает: окружение тестов решения 631 (а) — рынок и вселенная DEX ↔ DEX одной площадки на записи маршрута CAKE
//! routes_2026-10-29 (tests/route_common) и настоящей SQLite: пул CAKE-USDT PancakeSwap — у рынка, пул CAKE-USDT Uniswap снят с
//! рынка и отдан вселенной; строки фактов пробы на диске. Хэши кода — условные, в памяти писателя (узла нет).
//! Кто вызывает: tests/lowload_631_universe_facts.rs, tests/lowload_631_universe_side.rs (модуль route_common — у них).
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check, pools, parts}, storage/venue_state.rs.
#![allow(dead_code)]

use std::collections::BTreeMap;

use alloy_primitives::B256;
use chrono::{DateTime, Utc};
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::storage::venue_state;
use arb::venues::bsc_dex::check::facts_disk::{self, Fact, Out, Taxes};
use arb::venues::bsc_dex::check::facts_use;
use arb::venues::bsc_dex::check::state::Checks;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::registry::Entry;

use crate::route_common::{self, CAKE_USDT_PCS, CAKE_USDT_UNI, clean_taxes};

pub const MARKET: PoolRef = PoolRef::Contract(CAKE_USDT_PCS);
pub const OWN: PoolRef = PoolRef::Contract(CAKE_USDT_UNI);

/// Итог пробы: покупка и продажа прошли с газом `gas`.
fn passed(gas: u64) -> Out {
    Out::Ok {
        gas_buy: gas,
        gas_approve_buy: 0,
        gas_sell: Some(gas),
        gas_approve_sell: Some(0),
        wrap: None,
        taxes: Some(Taxes::of(&clean_taxes())),
        single: false,
        miss: None,
    }
}

/// Факт пула `e`, измеренный в `at`; хэши — условные.
pub fn fact(p: &Parts, e: &Entry, at: DateTime<Utc>, gas: u64) -> Fact {
    let mut id = facts_disk::ident(&p.ctx, e);
    id.hashes = facts_disk::hashed(e, &id).into_iter().map(|a| (a, B256::repeat_byte(3))).collect::<BTreeMap<_, _>>();
    Fact { v: facts_disk::FORMAT, at, block: 1, id, out: passed(gas) }
}

/// Рынок и вселенная одной площадки: пул OWN — только у вселенной. Возвращает: части, Pools рынка, Pools вселенной.
pub async fn two() -> (Parts, Pools, Pools) {
    let p = route_common::parts().await;
    let own = p.registry.get(&OWN).unwrap();
    p.registry.retain(|e| e.pool.reference != OWN);
    let u = p.universe();
    u.reg.put(own);
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let market = p.pools(tx);
    let uni = Pools { ctx: p.service_ctx(), reg: u.reg.clone(), checks: fresh(&p), ..market.clone() };
    (p, market, uni)
}

/// Итоги вселенной нового процесса: пусто, рыночные — только чтение; хэши кода известны.
pub fn fresh(p: &Parts) -> Checks {
    let c = Checks::with_market(p.checks.clone(), p.universe().reg);
    let reg = p.universe().reg;
    for e in [MARKET, OWN].iter().filter_map(|r| reg.get(r)) {
        let known = fact(p, &e, Utc::now(), 0).id.hashes;
        c.facts().writer.remember(&known);
        p.checks.facts().writer.remember(&known);
    }
    c
}

pub async fn age(p: &Parts, v: Option<u64>) {
    let at = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(facts_use::NAME, at, v.map(|x| json!(x)), "тест").await.unwrap();
}

/// Строка факта пула на диске.
pub async fn on_disk(p: &Parts, r: &PoolRef) -> Option<Fact> {
    let id = serde_json::to_string(r).unwrap();
    let body = venue_state::load(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, &id).await.unwrap();
    body.map(|b| serde_json::from_str(&b).unwrap())
}

pub async fn save(p: &Parts, r: &PoolRef, f: &Fact) {
    let row = (serde_json::to_string(r).unwrap(), serde_json::to_string(f).unwrap());
    venue_state::save_many(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, vec![row]).await.unwrap();
}
