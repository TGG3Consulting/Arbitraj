//! Файл: tests/lowload_583_review.rs
//! Что делает: решение 583, правки по критике реализации (суд 19.12) на записях:
//! - Б1: снятый Disk-факт (настройку check.facts_max_age_s сняли на лету — R11; свежий откат или налог выше — путь settle
//!   через drop_disk) сбрасывает газ, налоги и обёртку с диска — пул не в котировке (select) до свежей пробы; при R11 все
//!   монеты с Disk-фактами возвращаются в «Перепроверить», и уже стоявшие в очереди тоже (без фильтра queued);
//!   факт свежей пробы (origin Probe) drop_disk не трогает;
//! - В1: писатель берёт копию карты и снимает из неё только записанное (то же at); более новый факт, положенный во время
//!   записи, остаётся (отмена писателя посреди записи ничего не теряет);
//! - М1: код HASHER (facts_disk.rs) исполнен на EVM ethereumjs (contracts/evmtest/extcodehash.mjs): запись
//!   tests/data/lowload_583_hasher/extcodehash.json — тот же код, ответ разбирается в хэши кода (keccak256 кода ArbExecutor и
//!   VirtualQuoter из contracts/out/, хэш пустого кода у счёта без кода, 0 у несуществующего — EIP-1052).
//!
//! Окружение — запись маршрута CAKE routes_2026-10-29 (tests/route_common, настоящая SQLite).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check::{facts_*, state}, quote::select}.

mod route_common;

use alloy_primitives::{Address, B256, hex};
use chrono::{Duration, Utc};
use serde_json::{Value, json};

use arb::core::types::{PoolRef, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::facts_disk::{self, Fact, Out};
use arb::venues::bsc_dex::check::facts_use::{self, Origin};
use arb::venues::bsc_dex::check::{facts_record, facts_restore};
use arb::venues::bsc_dex::quote::select;

use route_common::CAKE_USDT_PCS;

#[tokio::test]
async fn dropped_disk_fact_clears_gas_and_requeues() {
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let e = p.registry.get(&r).unwrap();
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(facts_use::NAME, v.clone(), Some(json!(3600)), "тест").await.unwrap();
    facts_restore::step(&pp);
    let now = Utc::now();
    p.checks.update_pool(&r, |f| f.origin = Some(Origin::Disk { at: now, block: 1, expires: now + Duration::seconds(3600) }));
    p.checks.facts().queued.lock().unwrap().insert(e.coin);
    assert!(select::usable(&p.quoting(), &e, Side::Buy, 18).is_ok(), "Disk-факт в сроке — в котировке");
    // R11: настройку сняли — газ и налоги с диска сброшены, монета снова в очередь (без фильтра queued).
    p.ctx.settings.set(facts_use::NAME, v, None, "тест").await.unwrap();
    let (coins, _) = facts_restore::step(&pp);
    assert_eq!(coins, vec![e.coin]);
    assert!(p.checks.facts().queued.lock().unwrap().is_empty(), "отметки «в очереди» сняты");
    let f = p.checks.pool_arc(&r);
    assert_eq!((f.gas_buy, f.gas_sell, f.taxes.is_none(), f.origin), (None, None, true, None));
    let why = select::usable(&p.quoting(), &e, Side::Buy, 18).unwrap_err();
    assert_eq!(why, "газ обмена не измерен пробным обменом", "до свежей пробы пул не в котировке");
}

#[tokio::test]
async fn drop_disk_keeps_probe_facts() {
    // Путь Б1 (settle → drop_disk): Disk-факт снимается целиком; факт свежей пробы — нет.
    let p = route_common::parts().await;
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let at = Utc::now();
    p.checks.update_pool(&r, |f| f.origin = Some(Origin::Probe { at, block: 5 }));
    facts_record::drop_disk(&p.checks, &r);
    assert_eq!(p.checks.pool_arc(&r).gas_buy, Some(120_000), "свежая проба не снимается");
    p.checks.update_pool(&r, |f| f.origin = Some(Origin::Disk { at, block: 5, expires: at }));
    facts_record::drop_disk(&p.checks, &r);
    let f = p.checks.pool_arc(&r);
    assert_eq!((f.gas_buy, f.gas_approve_sell, f.wrap_gas.is_none(), f.origin), (None, None, true, None));
}

fn fact(at: chrono::DateTime<Utc>) -> Fact {
    Fact { v: facts_disk::FORMAT, at, block: 1, id: Default::default(), out: Out::Gone { unmeasured: false, text: "откат".into() } }
}

#[test]
fn writer_clears_only_written() {
    let m = arb::venues::bsc_dex::check::facts_writer::Map::default();
    let (a, b) = (PoolRef::Contract(CAKE_USDT_PCS), PoolRef::Contract(Address::repeat_byte(7)));
    let t0 = Utc::now();
    m.put(a.clone(), fact(t0));
    m.put(b.clone(), fact(t0));
    let (copy, gas) = m.copy();
    assert_eq!((copy.len(), m.len()), (2, 2), "копия; карта до записи не очищается (отмена ничего не теряет)");
    // Во время записи пришёл более новый факт пула a — после записи он остаётся.
    m.put(a.clone(), fact(t0 + Duration::seconds(1)));
    m.written(&copy, &gas);
    assert_eq!(m.len(), 1);
    assert_eq!(m.copy().0[0].0, a);
}

#[test]
fn hasher_runs_on_evm_record() {
    let v: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/lowload_583_hasher/extcodehash.json").unwrap()).unwrap();
    assert_eq!(v["hasher"].as_str().unwrap(), facts_disk::HASHER, "запись — тот же код");
    let list: Vec<Address> = v["addresses"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().parse().unwrap()).collect();
    assert_eq!(facts_disk::calldata(&list).len(), 32 * list.len());
    let got = hex::decode(v["returned"].as_str().unwrap()).unwrap();
    let words = facts_disk::decode(list.len(), &got).expect("по слову на адрес");
    let want: Vec<B256> = v["expected"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().parse().unwrap()).collect();
    assert_eq!(words, want);
    assert_eq!(words[3], B256::ZERO, "несуществующий счёт — 0 (EIP-1052)");
    assert_eq!(facts_disk::decode(list.len(), &got[..32]), None, "короткий ответ — не принимается");
}
