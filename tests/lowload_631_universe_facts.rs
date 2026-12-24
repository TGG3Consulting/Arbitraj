//! Файл: tests/lowload_631_universe_facts.rs
//! Что делает: решение 631 (а) — факты пробы вселенной DEX ↔ DEX на диске, на записи маршрута CAKE routes_2026-10-29
//! (tests/route_common) и настоящей SQLite: пул CAKE-USDT PancakeSwap — у рынка, пул CAKE-USDT Uniswap снят с рынка и отдан
//! вселенной (монета — token0, как у подключения вселенной).
//! - вселенная пишет факт своего пула настоящим писателем (facts_writer::start) и после «перезапуска» (новые Checks) поднимает
//!   его: в проходе он уже годен;
//! - ключи подъёма раздельные: после вселенной рынок поднимает своё, и рынок не берёт чужой пул, вселенная — рыночный;
//! - без check.facts_max_age_s — ни записи, ни подъёма;
//! - строка на диске: новее — заменяет, старше — нет; у пула с другой монетой строка рынка главнее;
//!   строка сборки до решения 631 (без монеты) — рыночная.
//!
//! Хэши кода — условные, положены в память писателя (запрос к узлу не идёт).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check::{facts_*, state}, pools::listen}, storage/venue_state.rs.

mod route_common;

use std::collections::BTreeMap;

use alloy_primitives::B256;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::storage::venue_state;
use arb::venues::bsc_dex::check::facts_disk::{self, Fact, Out, Taxes};
use arb::venues::bsc_dex::check::facts_use::{self, Origin};
use arb::venues::bsc_dex::check::state::Checks;
use arb::venues::bsc_dex::check::{facts_merge, facts_record, facts_restore, facts_writer};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::registry::Entry;

use route_common::{CAKE_USDT_PCS, CAKE_USDT_UNI, USDT, clean_taxes};

const MARKET: PoolRef = PoolRef::Contract(CAKE_USDT_PCS);
const OWN: PoolRef = PoolRef::Contract(CAKE_USDT_UNI);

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
fn fact(p: &Parts, e: &Entry, at: DateTime<Utc>, gas: u64) -> Fact {
    let mut id = facts_disk::ident(&p.ctx, e);
    id.hashes = facts_disk::hashed(e, &id).into_iter().map(|a| (a, B256::repeat_byte(3))).collect::<BTreeMap<_, _>>();
    Fact { v: facts_disk::FORMAT, at, block: 1, id, out: passed(gas) }
}

/// Рынок и вселенная одной площадки: пул OWN — только у вселенной. Возвращает: части, Pools рынка, Pools вселенной.
async fn two() -> (Parts, Pools, Pools) {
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
fn fresh(p: &Parts) -> Checks {
    let c = Checks::with_peer(p.checks.clone());
    let reg = p.universe().reg;
    for e in [MARKET, OWN].iter().filter_map(|r| reg.get(r)) {
        let known = fact(p, &e, Utc::now(), 0).id.hashes;
        c.facts().writer.remember(&known);
        p.checks.facts().writer.remember(&known);
    }
    c
}

async fn age(p: &Parts, v: Option<u64>) {
    let at = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(facts_use::NAME, at, v.map(|x| json!(x)), "тест").await.unwrap();
}

/// Строка факта пула на диске.
async fn on_disk(p: &Parts, r: &PoolRef) -> Option<Fact> {
    let id = serde_json::to_string(r).unwrap();
    let body = venue_state::load(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, &id).await.unwrap();
    body.map(|b| serde_json::from_str(&b).unwrap())
}

async fn save(p: &Parts, r: &PoolRef, f: &Fact) {
    let row = (serde_json::to_string(r).unwrap(), serde_json::to_string(f).unwrap());
    venue_state::save_many(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, vec![row]).await.unwrap();
}

#[tokio::test]
async fn universe_writes_own_pool_and_restores_it() {
    let (p, _market, uni) = two().await;
    let e = uni.reg.get(&OWN).unwrap();
    // Настройки нет — на диск ничего.
    facts_restore::step(&uni);
    facts_record::gone(&uni.ctx, &uni.checks, &e, (false, "откат".into()), 7);
    assert!(uni.checks.facts().writer.is_empty(), "без настройки вселенная не пишет");
    age(&p, Some(3600)).await;
    facts_restore::step(&uni);
    facts_record::gone(&uni.ctx, &uni.checks, &e, (false, "откат".into()), 8);
    let writer = facts_writer::start(&uni);
    let saved = async {
        while on_disk(&p, &OWN).await.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), saved).await.expect("факт вселенной на диске");
    drop(writer);
    let f = on_disk(&p, &OWN).await.unwrap();
    assert_eq!((f.block, f.id.coin), (8, Some(e.coin)));
    // «Перезапуск»: новые итоги вселенной, факт — с диска.
    let again = Pools { checks: fresh(&p), ..uni.clone() };
    facts_restore::step(&again);
    facts_restore::restore(&again).await;
    assert!(matches!(again.checks.pool_arc(&OWN).origin, Some(Origin::Disk { block: 8, .. })), "поднят");
    assert!(facts_use::skip(&again.checks.pool_arc(&OWN), again.checks.facts(), &OWN, true).is_some(), "в первом проходе не пробуется");
}

#[tokio::test]
async fn market_restores_after_universe_and_each_takes_its_pools() {
    let (p, market, uni) = two().await;
    age(&p, Some(3600)).await;
    let at = Utc::now() - Duration::seconds(600);
    // Рыночная строка — как её писала сборка до решения 631 (без монеты): рынок её берёт.
    let mut mine = fact(&p, &market.reg.get(&MARKET).unwrap(), at, 91_000);
    mine.id.coin = None;
    save(&p, &MARKET, &mine).await;
    save(&p, &OWN, &fact(&p, &uni.reg.get(&OWN).unwrap(), at, 92_000)).await;
    facts_restore::step(&uni);
    facts_restore::restore(&uni).await;
    assert!(uni.checks.facts().fact(&MARKET).is_none(), "рыночный пул вселенная не поднимает");
    assert_eq!(uni.checks.facts().fact(&OWN).map(|f| f.at), Some(at));
    assert_eq!(uni.checks.pool_arc(&MARKET).gas_buy, Some(120_000), "и видит рыночный факт");
    facts_restore::step(&market);
    facts_restore::restore(&market).await;
    assert_eq!(market.checks.facts().fact(&MARKET).map(|f| f.at), Some(at), "подъём рынка после вселенной не пропущен");
    assert_eq!(market.checks.pool_arc(&MARKET).gas_buy, Some(91_000));
    assert!(market.checks.facts().fact(&OWN).is_none(), "пул вселенной рынок не поднимает");
    assert_eq!(uni.checks.pool_arc(&OWN).gas_buy, Some(92_000));
}

#[tokio::test]
async fn older_or_other_side_fact_does_not_spoil_market_row() {
    let (p, market, _uni) = two().await;
    let e = market.reg.get(&MARKET).unwrap();
    let now = Utc::now();
    let text = |f: &Fact| serde_json::to_string(f).unwrap();
    let (old, new) = (fact(&p, &e, now - Duration::seconds(60), 1), fact(&p, &e, now, 2));
    for who in [true, false] {
        assert!(facts_merge::pool(who, 3600, &text(&old), &text(&new)), "новее — заменяет");
        assert!(!facts_merge::pool(who, 3600, &text(&new), &text(&old)), "старше — нет");
    }
    // Тот же пул у вселенной другой стороной: монета — USDT.
    let other = |at| {
        let mut f = fact(&p, &e, at, 3);
        f.id.coin = Some(USDT);
        f
    };
    assert!(!facts_merge::pool(false, 3600, &text(&old), &text(&other(now))), "вселенная строку рынка не трогает");
    assert!(facts_merge::pool(false, 30, &text(&old), &text(&other(now))), "истёкшую — заменяет");
    assert!(facts_merge::pool(true, 3600, &text(&other(now)), &text(&old)), "рынок свою сторону пишет всегда");
    assert!(facts_merge::pool(false, 3600, "битая", &text(&old)));
    // Строка сборки до решения 631 (без монеты) — рыночная.
    let mut before = old.clone();
    before.id.coin = None;
    assert!(!facts_merge::pool(false, 3600, &text(&before), &text(&new)));
    assert!(facts_merge::pool(true, 3600, &text(&before), &text(&new)));
    // И в базе: более старый факт остаётся за бортом.
    let id = serde_json::to_string(&MARKET).unwrap();
    for f in [&new, &old] {
        let row = vec![(id.clone(), text(f))];
        let rule = |o: &str, n: &str| facts_merge::pool(false, 3600, o, n);
        venue_state::merge_many(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, row, rule).await.unwrap();
    }
    assert_eq!(on_disk(&p, &MARKET).await, Some(new));
    // Факт с другой стороной рынок не поднимает: тождество не совпало.
    age(&p, Some(3600)).await;
    save(&p, &MARKET, &other(now)).await;
    facts_restore::step(&market);
    facts_restore::restore(&market).await;
    assert!(market.checks.facts().fact(&MARKET).is_none());
    assert!(market.checks.facts().stale(&e.coin), "монета — первой на пробу");
}
