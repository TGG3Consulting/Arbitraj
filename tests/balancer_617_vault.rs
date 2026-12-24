//! Файл: tests/balancer_617_vault.rs
//! Что проверяет: решение 617 — класс 23 (Balancer V3) записей до паузы привязан к коду хранилища (exec/executor/live_vault.rs):
//! 1. привязки сборки = vault.json записей; код Base из сети (vault.runtime.hex) даёт keccak256 привязки;
//! 2. по локальному узлу: код не прочитан, узел другой сети, другой код и другой dex.vault — шаг закрыт с причиной, тот же код — открыт; у записей
//!    без привязки (v5, BSC) правило прежнее;
//! 3. событие владельцу (exec/bv3_watch.rs step): только переход «пауза → снята», первое наблюдение — молча.
//!
//! От чего зависит: route_common, v4native_node (локальный узел).

mod route_common;
mod v4native_node;

use alloy_primitives::{Address, Bytes, keccak256};
use serde_json::{Value, json};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::exec::bv3_watch::{self, Step};
use arb::venues::bsc_dex::exec::executor::code::Version;
use arb::venues::bsc_dex::exec::executor::live_vault;
use arb::venues::bsc_dex::exec::native_warm;
use v4native_node::Node;

const BASE: &str = "tests/data/executor_v7_base_live_2026-12-01";
const DEX: &str = "x-617-bv3";

fn vault_code() -> Bytes {
    std::fs::read_to_string(format!("{BASE}/vault.runtime.hex")).unwrap().trim().parse().unwrap()
}

#[test]
fn bindings_are_the_recorded_vaults() {
    let want = [
        (Version::V7, "executor_v7_ethereum_live_2026-11-05"),
        (Version::V7, "executor_v7_base_live_2026-12-01"),
        (Version::V7, "executor_v7_arbitrum_live_2026-12-01"),
        (Version::V6, "executor_v6_arbitrum_live_2026-12-01"),
    ];
    assert_eq!(live_vault::all().len(), want.len());
    for (b, (v, dir)) in live_vault::all().iter().zip(want) {
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(format!("tests/data/{dir}/vault.json")).unwrap()).unwrap();
        assert_eq!((b.version, b.chain_id), (Some(v), doc["chain_id"].as_u64().unwrap()), "{dir}");
        assert_eq!(format!("{:#x}", b.vault), doc["vault"].as_str().unwrap(), "{dir}");
        assert_eq!(b.keccak256.to_string(), doc["keccak256"].as_str().unwrap(), "{dir}");
    }
    let base = live_vault::all().iter().find(|b| b.chain_id == 8453).unwrap();
    assert_eq!(keccak256(vault_code()), base.keccak256);
}

#[tokio::test]
async fn step_is_open_only_on_the_recorded_vault_code() {
    // Площадка Base, как в работе: адрес узла — только её собственный (evm_profiles::local_only), сеть узла сверяется.
    let mut ctx = route_common::ctx().await;
    ctx.place = Place { id: "base_dex", all: &["base_dex"] };
    let n = Node::start().await;
    n.attach(&ctx).await;
    let vault = live_vault::all()[1].vault;
    let (venue, dex) = (Scope::Venue("base_dex".into()), Scope::Dex(DEX.into()));
    for (k, scope, v) in [
        ("dex.chain", &venue, json!("base")),
        ("dex.evm_chain_id", &venue, json!(8453)),
        ("bsc.node_http_url", &venue, json!(n.url)),
        ("dex.kind", &dex, json!("balancer_v3")),
        ("dex.vault", &dex, json!(format!("{vault:#x}"))),
    ] {
        ctx.settings.set(k, scope.clone(), Some(v), "тест").await.unwrap();
    }
    assert_eq!(ctx.chain_id(), Some(8453));
    let base = Some(8453);
    let ok = || live_vault::ok(&ctx, DEX, Version::V7, base);
    let why = || live_vault::why(&ctx, DEX, Version::V7, base).unwrap_or_default();
    assert!(!ok() && why().contains("ещё не прочитан"), "{}", why());
    // Узел другой сети (56): его код не берётся, сверка повторится.
    n.code(vault, vault_code());
    assert!(native_warm::once(&ctx).await, "узел другой сети — нужен повтор");
    assert!(!ok() && why().contains("ещё не прочитан"), "{}", why());
    // Узел своей сети, другой код по тому же адресу — закрыто.
    n.chain(8453);
    n.code(vault, Bytes::from_static(&[0x60, 0x00]));
    assert!(!native_warm::once(&ctx).await, "узел ответил");
    assert!(!ok() && why().contains("не тот, что в записи"), "{}", why());
    n.code(vault, vault_code());
    assert!(!native_warm::once(&ctx).await, "узел ответил");
    assert!(ok() && why().is_empty(), "{}", why());
    assert_eq!(live_vault::checked(&ctx).len(), 1);
    n.taken();
    native_warm::once(&ctx).await;
    assert!(n.taken().is_empty(), "сверенный код больше не читается");
    // Другое хранилище в настройке.
    let other = json!(format!("{:#x}", Address::repeat_byte(0xba)));
    ctx.settings.set("dex.vault", dex, Some(other), "тест").await.unwrap();
    assert!(!ok() && why().contains("не хранилище записи"), "{}", why());
    // Записи без привязки — как были.
    assert!(live_vault::ok(&ctx, DEX, Version::V5, base) && live_vault::ok(&ctx, DEX, Version::V7, Some(56)));
}

#[test]
fn owner_hears_only_the_unpause() {
    use Step::{Closed, First, Opened, Same};
    for (was, paused, want) in [
        (None, true, First),
        (None, false, First),
        (Some("1"), true, Same),
        (Some("1"), false, Opened),
        (Some("0"), false, Same),
        (Some("0"), true, Closed),
    ] {
        assert_eq!(bv3_watch::step(was, paused), want, "{was:?} → {paused}");
    }
}
