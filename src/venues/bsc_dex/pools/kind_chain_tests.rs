//! Файл: venues/bsc_dex/pools/kind_chain_tests.rs
//! Что проверяет: решение 585 (П1) — пометка «требует проверки узлом» справочника config/first_run_dex.json:
//! 1. каждая помеченная строка Arbitrum со всеми своими настройками и dex.pool_enabled = да — отказ с этой причиной;
//!    solidly_v1 — строгий вариант; ключ — «id@arbitrum» (families::all видит его своим), ключ без сети и ключ с другим
//!    именем и dex.indexer_id — тоже отказ;
//! 2. та же строка без пометки — отказа по ней нет, остальные помеченные отказывают.
//!
//! Живые сети — kind_chain_live_tests.rs. Кто вызывает: cargo test (модуль tests в kind_chain.rs).
//! От чего зависит: hashflow/recovery_tests.rs (окружение на настоящей SQLite), pools/families.rs, settings. Моков нет.

use super::super::families;
use super::super::family_variant::Variant;
use super::*;
use crate::settings::evm_profiles;
use crate::venues::bsc_dex::ctx::Place;
use crate::venues::bsc_dex::ctx_place::key_of;
use crate::venues::bsc_dex::hashflow::recovery_tests::{directory, parts};
use alloy_primitives::Address;
use serde_json::json;

#[path = "kind_chain_live_tests.rs"]
mod live;

const BOOK: &str = include_str!("../../../../config/first_run_dex.json");
const ARB: u64 = evm_profiles::ARBITRUM_ONE;

/// Строки справочника сети. Паника — справочник повреждён.
fn book(chain: u64) -> Vec<Value> {
    let all: Vec<Value> = serde_json::from_str(BOOK).unwrap();
    all.into_iter().filter(|e| e["chain_id"] == chain).collect()
}

fn id(row: &Value) -> &str {
    row["id"].as_str().unwrap()
}

fn is_marked(row: &Value) -> bool {
    row["source"].as_str().unwrap().contains(UNVERIFIED)
}

async fn set(ctx: &Ctx, name: &str, scope: Scope, v: Value) {
    let done = ctx.settings.set(name, scope.clone(), Some(v), "тест").await;
    done.unwrap_or_else(|e| panic!("{name} {scope:?}: {e:?}"));
}

/// Окружение площадки сети с её идентичностью (четыре площадки DEX в процессе; сеть по умолчанию — bsc).
async fn market(chain: u64) -> Ctx {
    let dir = directory("dex-mark", chain);
    let ctx = parts(&dir, chain, Address::ZERO).await.ctx.clone();
    let (net, mode) =
        evm_profiles::by_chain_id(chain).map_or(("bsc", "legacy"), |p| (p.chain, p.gas_mode));
    set(&ctx, "dex.default_chain", Scope::Global, json!("bsc")).await;
    for (name, v) in [
        ("dex.chain", json!(net)),
        ("dex.evm_chain_id", json!(chain)),
        ("dex.gas_mode", json!(mode)),
    ] {
        set(&ctx, name, Scope::Venue(ctx.place.id.into()), v).await;
    }
    assert_eq!(ctx.chain_id(), Some(chain));
    ctx
}

/// Задаёт настройки строки и включает DEX. Возвращает ключ области «DEX» этой площадки.
async fn enable(ctx: &Ctx, row: &Value) -> String {
    let key = key_of(id(row), ctx.dex_suffix().unwrap().as_deref());
    for (name, v) in row["settings"].as_object().unwrap() {
        set(ctx, name, Scope::Dex(key.clone()), v.clone()).await;
    }
    set(
        ctx,
        "dex.pool_enabled",
        Scope::Dex(key.clone()),
        json!(true),
    )
    .await;
    key
}

#[tokio::test]
async fn every_marked_arbitrum_row_is_refused_until_verified() {
    let ctx = market(ARB).await;
    let reason = format!("не подключена: адрес {UNVERIFIED}");
    let (marked, official): (Vec<_>, Vec<_>) = book(ARB).into_iter().partition(is_marked);
    assert!(!marked.is_empty() && !official.is_empty());
    let mut would_run = 0;
    for row in &marked {
        let key = enable(&ctx, row).await;
        assert_eq!(key, format!("{}@arbitrum", id(row)));
        let family = families::all(&ctx).into_iter().find(|f| f.id == key);
        let family = family.unwrap_or_else(|| panic!("{key}: не своя DEX площадки"));
        if row["settings"]["dex.kind"] == "solidly_v1" {
            assert_eq!(family.variant, Variant::SolidlyClassic, "{key}");
            let need = families::required(&ctx, family);
            assert!(need.contains(&"dex.factory_runtime_hash"), "{key}");
            assert!(need.contains(&"dex.pool_code_hashes"), "{key}");
        }
        let why = families::classify(&ctx, &key).unwrap_err();
        assert!(why.contains(&reason), "{key}: {why}");
        // Ключ без сети — так он выглядит, когда площадка DEX в процессе одна.
        assert!(allowed(&ctx, id(row)).is_err(), "{key}");
        match families::configured_ready(&ctx, &key) {
            Ok(_) => would_run += 1,
            Err(w) => assert!(!w.contains(UNVERIFIED), "{key}: {w}"),
        }
    }
    assert!(
        would_run > 0,
        "без пометки не включилась бы ни одна — проверка ничего не доказывает"
    );
    for row in &official {
        allowed(&ctx, &format!("{}@arbitrum", id(row))).unwrap();
    }
    // Ключ с другим именем, привязанный к строке индексатора dex.indexer_id.
    let own = Scope::Dex("own-name@arbitrum".into());
    allowed(&ctx, "own-name@arbitrum").unwrap();
    set(&ctx, "dex.indexer_id", own, json!(id(&marked[0]))).await;
    assert!(
        allowed(&ctx, "own-name@arbitrum")
            .unwrap_err()
            .contains(&reason)
    );
    // Площадка одна в процессе: пометка действует и на ключ этой площадки.
    let mut alone = ctx.clone();
    alone.place = Place {
        id: "arb_dex",
        all: &["arb_dex"],
    };
    let key = key_of(id(&marked[0]), alone.dex_suffix().unwrap().as_deref());
    assert!(
        families::classify(&alone, &key)
            .unwrap_err()
            .contains(&reason)
    );
}

#[test]
fn removing_the_mark_lifts_only_its_own_refusal() {
    let all: Vec<Value> = serde_json::from_str(BOOK).unwrap();
    let marks: Vec<usize> = (0..all.len()).filter(|i| is_marked(&all[*i])).collect();
    for &i in &marks {
        let mut book = all.clone();
        let source = book[i]["source"].as_str().unwrap().replace(UNVERIFIED, "");
        book[i]["source"] = json!(source);
        let rows = Rows::parse(&Value::Array(book).to_string());
        for &k in &marks {
            assert_eq!(rows.is_marked(id(&all[k]), ARB), k != i, "{}", id(&all[k]));
        }
        assert!(rows.has(
            ARB,
            &[all[i]["settings"]["dex.kind"].as_str().unwrap()],
            false
        ));
        assert!(rows.has(ARB, &["solidly_v1"], true));
    }
}
