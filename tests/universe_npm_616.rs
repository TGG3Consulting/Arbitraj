//! Файл: tests/universe_npm_616.rs
//! Что делает: решение 616, п. 7 — старые пулы по менеджерам позиций на записях узлов (tests/data/universe_npm_2026-12-24):
//! - формы (universe_npm.rs): позиция → ключ пула → вопрос → пул; вопросы и число пулов — как у сборщика записи;
//! - полный обход менеджера Camelot V4 (Arbitrum, 2820 номеров, 40 пулов) через локальный узел с записанными ответами:
//!   пулы без повторов, место обхода в базе, второй проход новых номеров не читает заново;
//! - вид без dex.position_manager, менеджер чужой фабрики — пропуск с причиной; Ethereum и сеть без номера — без обхода.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common (ctx), universe_npm_common (узел записи)}, arb::venues::bsc_dex::pools::{universe_import, universe_npm, universe_store}.

mod route_common;
mod universe_npm_common;

use std::collections::HashSet;
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy_primitives::{Address, Bytes};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_npm::{self as npm, Form, Key};
use arb::venues::bsc_dex::pools::universe_store::{self as store, SRC_IMPORT, UniPool};
use arb::venues::bsc_dex::pools::{universe_import, universe_wave2::Fails, universe_waves::Cfg};

use universe_npm_common::{DIR, MC, set};

/// Записанные ответы: null — откат. Ошибок нет (паника теста).
fn answers(v: &Value) -> Vec<Result<Bytes, String>> {
    let one = |x: &Value| x.as_str().map(|s| s.parse().unwrap()).ok_or_else(|| "откат".to_string());
    v.as_array().unwrap().iter().map(one).collect()
}

/// Ключи без повторов в порядке позиций. Ошибок нет.
fn unique(keys: impl Iterator<Item = Key>) -> Vec<Key> {
    let mut seen = HashSet::new();
    keys.filter(|k| seen.insert(*k)).collect()
}

#[test]
fn every_form_finds_recorded_pools() {
    for (name, want) in [("bsc_pancake_v3", 3), ("base_uniswap_v3", 10), ("arbitrum_camelot_v4", 6), ("base_quickswap_v4", 1), ("base_uniswap_v4", 51), ("bsc_infinity_cl", 4)] {
        let r: Value = serde_json::from_str(&std::fs::read_to_string(format!("{DIR}/{name}.json")).unwrap()).unwrap();
        let form = match r["form"].as_str().unwrap() {
            "v3" => Form::V3,
            "algebra" => Form::Algebra,
            "v4" => Form::V4,
            _ => Form::InfCl,
        };
        let adr = |k: &str| Address::from_str(r[k].as_str().unwrap()).unwrap();
        let (manager, owner) = (adr("manager"), adr("owner"));
        let (keys, asked, got) = if form.by_id() {
            assert_eq!(answers(&r["liquidity"]).iter().filter(|a| npm::alive(a)).count(), r["info"].as_array().unwrap().len(), "{name}");
            (unique(answers(&r["info"]).iter().filter_map(npm::info_key)), &r["key_calls"], &r["keys"])
        } else {
            (unique(answers(&r["positions"]).iter().filter_map(|a| form.position(a))), &r["pool_calls"], &r["pools"])
        };
        assert_eq!(keys.len(), want, "{name}");
        for ((k, call), a) in keys.iter().zip(asked.as_array().unwrap()).zip(answers(got)) {
            assert_eq!(npm::ask(k, owner, manager).1.to_string(), call.as_str().unwrap(), "{name}");
            let (at, id, x, y) = npm::pool(form, k, owner, &a).unwrap_or_else(|| panic!("{name}: {k:?}: {a:?}"));
            assert!(!at.is_zero() && x < y && id.is_some() == form.by_id(), "{name}");
        }
        // Ключ другого пула того же менеджера с этим PoolId не сходится.
        if form.by_id() {
            assert!(npm::pool(form, &keys[0], owner, &answers(got)[1]).is_none(), "{name}");
        }
    }
}

/// Один проход обхода: найденные пулы и число вызовов узла.
async fn pass(p: &Parts, asked: &AtomicUsize) -> Vec<UniPool> {
    let (tx, mut rx) = mpsc::channel(256);
    let (cfg, mut fails) = (Cfg { mc: MC.parse().unwrap(), batch: 100 }, Fails::default());
    asked.store(0, Ordering::SeqCst);
    universe_import::run(&p.ctx, &p.universe(), &cfg, 7, (&tx, &Notify::new()), &mut fails).await;
    assert!(fails.0.is_none(), "{:?}", fails.0);
    drop(tx);
    let mut out = Vec::new();
    while let Some(part) = rx.recv().await {
        out.extend(part);
    }
    out
}

#[tokio::test]
async fn full_scan_keeps_place_and_names_skipped_kinds() {
    let (p, r, asked, _) = universe_npm_common::stand(route_common::ctx().await).await;
    let dex = || Scope::Dex("camelot-v4".into());
    let venue = || Scope::Venue("bsc_dex".into());

    let first = pass(&p, &asked).await;
    let last = r["last"].as_u64().unwrap();
    assert_eq!(first.len() as u64, r["pools"].as_u64().unwrap());
    assert_eq!(first.iter().map(|x| x.address).collect::<HashSet<_>>().len(), first.len(), "повторы");
    assert!(first.iter().all(|x| x.family == "camelot-v4" && x.source == SRC_IMPORT && x.block == 7 && x.id.is_none()));
    assert_eq!(asked.load(Ordering::SeqCst) as u64, last + first.len() as u64 + 3, "номер — один вызов, пул — один");
    assert_eq!(store::last(&p.ctx, "camelot-v4", SRC_IMPORT).await.unwrap(), Some(last + 1));
    let note = p.universe().status().import.unwrap();
    assert!(note.contains("менеджерам позиций: camelot-v4") && note.contains("pancakeswap_v3: dex.position_manager не задан"), "{note}");

    // Второй проход: отступ на пачки, которые могли не дойти до предотбора, и ничего больше.
    pass(&p, &asked).await;
    assert!(asked.load(Ordering::SeqCst) as u64 <= 1800 + first.len() as u64 + 3, "{asked:?}");

    // Менеджер чужой фабрики — вид пропущен с причиной; Ethereum — без обхода, узел не спрашивается.
    set(&p, "dex.factory", dex(), json!(MC)).await;
    assert!(pass(&p, &asked).await.is_empty());
    assert!(p.universe().status().import.unwrap().contains("а не с dex.factory"));
    for (chain, why) in [(Some(1), "из событий своего узла"), (None, "не задана (dex.evm_chain_id)")] {
        p.ctx.settings.set("dex.evm_chain_id", venue(), chain.map(|n: u64| json!(n)), "тест").await.unwrap();
        for _ in 0..100 {
            if p.ctx.chain_id() == chain {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(pass(&p, &asked).await.is_empty());
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        assert!(p.universe().status().import.unwrap().contains(why));
    }
}
