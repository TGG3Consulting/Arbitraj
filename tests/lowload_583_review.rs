//! Файл: tests/lowload_583_review.rs
//! Что делает: решение 583, правки по критике реализации (суд 19.12) на записях:
//! - Б1: снятый Disk-факт (настройку check.facts_max_age_s сняли на лету — R11; свежий откат или налог выше — путь settle
//!   настоящим вызовом, повторная проба кончается помехой: факты всех пулов монеты сняты до проб, В5) сбрасывает газ,
//!   налоги и обёртку с диска — пул не в котировке (select) до свежей пробы; при R11 все монеты с Disk-фактами возвращаются
//!   в «Перепроверить»;
//!   факт свежей пробы (origin Probe) drop_disk не трогает;
//! - В1: писатель берёт копию карты и снимает из неё только записанное (то же at); более новый факт, положенный во время
//!   записи, остаётся; отменённый писатель оставляет факт, следующий пишет его без новой пробы (настоящая SQLite);
//! - М1: код HASHER (facts_disk.rs) исполнен на EVM ethereumjs (contracts/evmtest/extcodehash.mjs): запись
//!   tests/data/lowload_583_hasher/extcodehash.json — тот же код, ответ разбирается в хэши кода (keccak256 кода ArbExecutor и
//!   VirtualQuoter из contracts/out/, хэш пустого кода у счёта без кода, 0 у несуществующего — EIP-1052);
//! - Т-и: тот же запрос на двух настоящих узлах Ethereum (запись node_ethereum.json, contracts/evmtest/extcodehash_node.mjs).
//!
//! Окружение — запись маршрута CAKE routes_2026-10-29 (tests/route_common, настоящая SQLite).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check::{facts_*, state}, quote::select}.

mod route_common;

use std::sync::Arc;

use alloy_primitives::{Address, B256, U256, hex};
use chrono::{Duration, Utc};
use serde_json::{Value, json};

use arb::core::types::{PoolRef, Side};
use arb::settings::scope::Scope;
use arb::storage::venue_state;
use arb::venues::bsc_dex::check::facts_disk::{self, Fact, Out};
use arb::venues::bsc_dex::check::facts_use::{self, Acc, Origin};
use arb::venues::bsc_dex::check::taxes_one::One;
use arb::venues::bsc_dex::check::taxes_util::Sources;
use arb::venues::bsc_dex::check::{facts_record, facts_restore, facts_writer};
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
    assert!(select::usable(&p.quoting(), &e, Side::Buy, 18).is_ok(), "Disk-факт в сроке — в котировке");
    // R11: настройку сняли — газ и налоги с диска сброшены, монета снова в очередь.
    p.ctx.settings.set(facts_use::NAME, v, None, "тест").await.unwrap();
    let (coins, _) = facts_restore::step(&pp);
    assert_eq!(coins, vec![e.coin]);
    let f = p.checks.pool_arc(&r);
    assert_eq!((f.gas_buy, f.gas_sell, f.taxes.is_none(), f.origin), (None, None, true, None));
    let why = select::usable(&p.quoting(), &e, Side::Buy, 18).unwrap_err();
    assert_eq!(why, "газ обмена не измерен пробным обменом", "до свежей пробы пул не в котировке");
}

#[tokio::test]
async fn conflict_drops_all_disk_facts_of_coin() {
    // Путь Б1 целиком (facts_record::settle): свежий откат у монеты — сняты факты ВСЕХ её пулов, а повторная проба
    // кончилась помехой (узел в окружении не задан): значений с диска в памяти не осталось.
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let at = Utc::now();
    let refs = [PoolRef::Contract(CAKE_USDT_PCS), PoolRef::Contract(route_common::CAKE_USDT_UNI)];
    for r in &refs {
        let o = Origin::Disk { at, block: 1, expires: at + Duration::seconds(3600) };
        p.checks.update_pool(r, |f| f.origin = Some(o));
    }
    p.checks.facts().keep_gas(route_common::CAKE, 51_000, at + Duration::seconds(3600));
    let pools: Vec<_> = refs.iter().map(|r| (p.registry.get(r).unwrap(), None)).collect();
    let used = vec![(0, Arc::new(fact(at))), (1, Arc::new(fact(at)))];
    let sources = Sources::default();
    let one = One {
        ctx: &p.ctx,
        reg: &p.registry,
        checks: &p.checks,
        tokens: &p.tokens,
        sources: &sources,
        coin: route_common::CAKE,
        usdt: route_common::USDT,
        heads: &pp.heads,
        wallet: Address::repeat_byte(1),
        probe: U256::from(20u64) * U256::from(10u64).pow(U256::from(18u64)),
        usdt_dec: 18,
    };
    let mut acc = Acc { failed: vec!["свежий откат другого пула".into()], ..Default::default() };
    let oldest = facts_record::settle(&one, &pools, used, &mut acc).await.unwrap();
    assert_eq!(oldest, None, "Disk-факты не взяты — checked_at не от них");
    assert_eq!(p.checks.transfer_gas(&route_common::CAKE), None, "В4: газ перевода с диска снят вместе с фактами");
    assert_eq!(acc.env.len(), 2, "обе повторные пробы — помеха: {:?}", acc.env);
    for r in &refs {
        let f = p.checks.pool_arc(r);
        assert_eq!((f.gas_buy, f.gas_sell, f.taxes.is_none(), f.origin), (None, None, true, None), "{r:?}");
    }
}

#[tokio::test]
async fn drop_disk_keeps_probe_facts() {
    // drop_disk: Disk-факт снимается целиком; факт свежей пробы — нет.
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

#[tokio::test]
async fn cancelled_writer_leaves_fact_to_next() {
    // Писатель съел сигнал и отменён посреди записи — следующий пишет оставшееся сам, без новой пробы. База настоящая.
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let w = &p.checks.facts().writer;
    w.put(r.clone(), fact(Utc::now()));
    let first = facts_writer::start(&pp);
    tokio::task::yield_now().await;
    drop(first);
    let _second = facts_writer::start(&pp);
    let wait = async {
        while !w.is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), wait).await.expect("второй писатель записал");
    let rows = venue_state::list(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, "").await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(serde_json::from_str::<PoolRef>(&rows[0].0).unwrap(), r);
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

#[test]
fn hasher_runs_on_ethereum_nodes_record() {
    // Т-и: запрос бота (подмена кода, адреса словами) на двух узлах Ethereum, закреплённый блок; ожидание — keccak256 кода.
    let v: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/lowload_583_hasher/node_ethereum.json").unwrap()).unwrap();
    let list: Vec<Address> = v["addresses"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().parse().unwrap()).collect();
    let (call, over) = (&v["params"][0], &v["params"][2]);
    assert_eq!(call["input"].as_str().unwrap(), hex::encode_prefixed(facts_disk::calldata(&list)), "запрос — тот же, что у бота");
    assert_eq!(over[call["to"].as_str().unwrap()]["code"].as_str().unwrap(), facts_disk::HASHER);
    let got = facts_disk::decode(list.len(), &hex::decode(v["returned"].as_str().unwrap()).unwrap()).expect("по слову на адрес");
    let want: Vec<B256> = v["expected"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().parse().unwrap()).collect();
    assert_eq!(got, want);
    assert!(got[..8].iter().all(|h| *h != B256::ZERO) && got[8] == B256::ZERO, "у восьми контрактов код есть");
}
