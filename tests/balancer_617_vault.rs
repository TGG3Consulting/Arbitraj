//! Файл: tests/balancer_617_vault.rs
//! Что проверяет: решение 617 — класс 23 (Balancer V3) записей до паузы привязан к коду хранилища (exec/executor/live_vault.rs):
//! 1. привязки сборки = vault.json записей; код Base из сети (vault.runtime.hex) даёт keccak256 привязки;
//! 2. по локальному узлу: код не прочитан, другой код и другой dex.vault — шаг закрыт с причиной, тот же код — открыт; у записей
//!    без привязки (v5, BSC) правило прежнее;
//! 3. событие владельцу (exec/bv3_watch.rs step): только переход «пауза → снята», первое наблюдение — молча.
//!
//! От чего зависит: route_common, v4native_node (локальный узел).

mod route_common;
mod v4native_node;

use alloy_primitives::{Address, Bytes, keccak256};
use serde_json::{Value, json};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::bv3_watch::{self, Step};
use arb::venues::bsc_dex::exec::executor::code::Version;
use arb::venues::bsc_dex::exec::executor::live_vault;
use arb::venues::bsc_dex::exec::native_warm;
use v4native_node::{Node, set};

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
    let p = route_common::parts().await;
    let n = Node::start().await;
    n.attach(&p.ctx).await;
    let vault = live_vault::all()[1].vault;
    set(&p, "dex.evm_chain_id", Scope::Venue("bsc_dex".into()), json!(8453)).await;
    // Ячейка сети окружения обновляется по рассылке изменений настроек.
    while p.ctx.chain_id() != Some(8453) {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    for (k, v) in [("dex.kind", json!("balancer_v3")), ("dex.pool_enabled", json!(true)), ("dex.vault", json!(format!("{vault:#x}")))] {
        set(&p, k, Scope::Dex(DEX.into()), v).await;
    }
    let base = Some(8453);
    let ok = || live_vault::ok(&p.ctx, DEX, Version::V7, base);
    let why = || live_vault::why(&p.ctx, DEX, Version::V7, base).unwrap_or_default();
    assert!(!ok() && why().contains("ещё не прочитан"), "{}", why());
    // Другой код по тому же адресу — закрыто.
    n.code(vault, Bytes::from_static(&[0x60, 0x00]));
    native_warm::once(&p.ctx).await;
    assert!(!ok() && why().contains("не тот, что в записи"), "{}", why());
    n.code(vault, vault_code());
    native_warm::once(&p.ctx).await;
    assert!(ok() && why().is_empty(), "{}", why());
    assert_eq!(live_vault::checked(&p.ctx).len(), 1);
    n.taken();
    native_warm::once(&p.ctx).await;
    assert!(n.taken().is_empty(), "сверенный код больше не читается");
    // Другое хранилище в настройке.
    set(&p, "dex.vault", Scope::Dex(DEX.into()), json!(format!("{:#x}", Address::repeat_byte(0xba)))).await;
    assert!(!ok() && why().contains("не хранилище записи"), "{}", why());
    // Записи без привязки — как были.
    assert!(live_vault::ok(&p.ctx, DEX, Version::V5, base) && live_vault::ok(&p.ctx, DEX, Version::V7, Some(56)));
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
