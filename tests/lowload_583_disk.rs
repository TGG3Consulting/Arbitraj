//! Файл: tests/lowload_583_disk.rs
//! Что делает: решение 583 (часть A), перепроверка критика 23.12 — настоящий подъём facts_restore::restore из настоящей
//! SQLite (venue_state pool_facts и token_gas) на записи маршрута CAKE routes_2026-10-29 (tests/route_common):
//! - М7: пул со свежим откатом этого процесса, сделанным ДО включения check.facts_max_age_s (origin пустой), факт с диска не
//!   получает; пул без свежей пробы — получает;
//! - В4: газ перевода с диска — со сроком: истёкшая строка не поднимается, истёкший в памяти не отдаётся; свежая проба его
//!   заменяет; снятая настройка (R11) снимает;
//! - М11 критика: монета, взятая с диска целиком (настоящий tax_pass::check, узла нет), в среднее время пробы не идёт;
//! - истёкший факт — монета в ярусе 0 (stale); свежая проба отметку снимает.
//!
//! Хэши кода — условные, положены в память писателя (запрос к узлу не идёт): EXTCODEHASH на узле — Т-и, tests/lowload_583_review.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::check::{facts_*, state}, storage/venue_state.rs.

mod route_common;

use std::collections::{BTreeMap, HashSet};

use alloy_primitives::B256;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use zeroize::Zeroizing;

use arb::core::types::PoolRef;
use arb::secrets::crypto::KdfParams;
use arb::settings::accounts::ROW_PROBE;
use arb::settings::scope::Scope;
use arb::storage::venue_state;
use arb::venues::bsc_dex::check::facts_disk::{self, Fact, Out, Taxes, TokenGas};
use arb::venues::bsc_dex::check::facts_use::{self, Origin};
use arb::venues::bsc_dex::check::tax_asks::Asks;
use arb::venues::bsc_dex::check::{facts_record, facts_restore, tax_pass};
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;

use route_common::{CAKE, CAKE_BTCB_UNI, CAKE_USDT_PCS, CAKE_USDT_UNI, USDT, clean_taxes};

/// Газ покупки в строке на диске (в памяти записи — 120 000).
const DISK_GAS: u64 = 99_000;

/// Строка факта пула на диске: проба прошла в `at`, тождество — нынешнее (хэши — в память писателя). Ошибок нет.
fn row(p: &Parts, r: &PoolRef, at: DateTime<Utc>) -> (String, String) {
    let e = p.registry.get(r).unwrap();
    let mut id = facts_disk::ident(&p.ctx, &e);
    id.hashes = facts_disk::hashed(&e, &id).into_iter().map(|a| (a, B256::repeat_byte(3))).collect::<BTreeMap<_, _>>();
    p.checks.facts().writer.remember(&id.hashes);
    let out = Out::Ok {
        gas_buy: DISK_GAS,
        gas_approve_buy: 0,
        gas_sell: Some(DISK_GAS),
        gas_approve_sell: Some(0),
        wrap: None,
        taxes: Some(Taxes::of(&clean_taxes())),
        single: false,
        miss: None,
    };
    let f = Fact { v: facts_disk::FORMAT, at, block: 1, id, out };
    (serde_json::to_string(r).unwrap(), serde_json::to_string(&f).unwrap())
}

#[tokio::test]
async fn restore_respects_fresh_probe_and_terms() {
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let [probed, quiet, expired] = [CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_BTCB_UNI].map(PoolRef::Contract);
    let (now, hour) = (Utc::now(), Duration::seconds(3600));
    let at = now - Duration::seconds(600);
    let (db, place) = (p.ctx.journal.db(), p.ctx.place.id);
    let rows = vec![row(&p, &probed, at), row(&p, &quiet, at), row(&p, &expired, now - hour * 2)];
    venue_state::save_many(db, place, facts_disk::KIND, rows).await.unwrap();
    let gas = |at, gas| serde_json::to_string(&TokenGas { v: facts_disk::FORMAT, at, gas }).unwrap();
    let rows = vec![(format!("{CAKE:#x}"), gas(at, 51_000)), (format!("{USDT:#x}"), gas(now - hour * 2, 40_000))];
    venue_state::save_many(db, place, facts_disk::GAS_KIND, rows).await.unwrap();

    // Настройки ещё нет: свежий откат пробы в пуле probed; на диск ничего не пишется.
    let e = p.registry.get(&probed).unwrap();
    facts_record::gone(&p.ctx, &p.checks, &e, (false, "откат".into()), 7);
    assert!(p.checks.facts().writer.is_empty());
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(facts_use::NAME, v.clone(), Some(json!(3600)), "тест").await.unwrap();
    facts_restore::step(&pp);
    facts_restore::restore(&pp).await;

    let (a, b) = (p.checks.pool_arc(&probed), p.checks.pool_arc(&quiet));
    assert_eq!((a.gas_buy, a.origin), (Some(120_000), None), "М7: поверх свежей пробы факт с диска не лёг");
    assert!(p.checks.facts().fact(&probed).is_none());
    assert_eq!((b.gas_buy, b.origin), (Some(DISK_GAS), Some(Origin::Disk { at, block: 1, expires: at + hour })));
    let old = p.registry.get(&expired).unwrap();
    assert!(p.checks.facts().stale(&old.coin), "истёкший факт пула — монета в ярусе 0");

    // В4: газ перевода — со сроком.
    assert_eq!(p.checks.transfer_gas(&CAKE), Some(51_000));
    assert_eq!(p.checks.transfer_gas(&USDT), None, "истёкшая строка не поднята");
    p.checks.facts().keep_gas(USDT, 40_000, now);
    assert_eq!(p.checks.transfer_gas(&USDT), None, "срок вышел — газа нет");
    p.ctx.settings.set(facts_use::NAME, v, None, "тест").await.unwrap();
    facts_restore::step(&pp);
    assert_eq!(p.checks.transfer_gas(&CAKE), None, "настройку сняли — газ с диска снят (R11)");
    p.checks.facts().keep_gas(CAKE, 51_000, now + hour);
    p.checks.set_transfer_gas(CAKE, 60_000);
    assert_eq!((p.checks.transfer_gas(&CAKE), p.checks.facts().gas(&CAKE)), (Some(60_000), None), "свежая проба главнее");

    facts_record::gone(&p.ctx, &p.checks, &old, (false, "откат".into()), 8);
    assert!(!p.checks.facts().stale(&old.coin), "свежая проба сняла отметку яруса 0");
}

/// Ключ примера EIP-155 (кошелёк строки «Пробы»; транзакций тест не шлёт).
const KEY: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Кошелёк строки «Пробы», свежая голова с временем и сумма пробы. Ошибок нет.
async fn ready(p: &Parts) {
    let pw = || Zeroizing::new("pw".to_string());
    p.ctx.vault.create(pw(), KDF).await.unwrap();
    p.ctx.vault.change(pw(), "wallet.test.key", Some(Zeroizing::new(KEY.into())), KDF).await.unwrap();
    let a = p.ctx.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "тест", "wallet.test.key", "bsc_dex", "тест").await.unwrap();
    a.map_set(ROW_PROBE, Some(&id), "тест").await.unwrap();
    let v = Scope::Venue("bsc_dex".into());
    for (n, x) in [("feed.stale_after_ms", json!(600_000)), ("check.probe_usdt", json!(20)), (facts_use::NAME, json!(3600))] {
        p.ctx.settings.set(n, v.clone(), Some(x), "тест").await.unwrap();
    }
    p.heads.observe(1);
    let now = Utc::now().timestamp() as u64;
    p.heads.remember_time(1, BlockTime { secs: now, millis: now * 1000 });
}

#[tokio::test]
async fn disk_only_coin_is_not_in_probe_time() {
    let p = route_common::parts().await;
    ready(&p).await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let at = Utc::now() - Duration::seconds(600);
    let rows = p.registry.by_coin(&CAKE).iter().map(|e| row(&p, &e.pool.reference, at)).collect();
    venue_state::save_many(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, rows).await.unwrap();
    facts_restore::step(&pp);
    facts_restore::restore(&pp).await;
    let list = [(CAKE, "CAKE".to_string())];
    let firsts = HashSet::from([CAKE]);
    let prog = p.checks.progress();
    let mut asks = Asks::new(&list, Default::default(), Default::default());
    for want in [None, Some(10_000)] {
        let pass = tax_pass::check(&pp, &list, USDT, &mut HashSet::new(), &firsts, &mut asks).await;
        assert_eq!((pass.ok, prog.tried()), (1, 0), "налоги взяты с диска, проб нет: ждут {:?}", pass.waiting);
        assert_eq!(prog.avg_ms(), want, "среднее время пробы прежнее, а не ноль");
        if want.is_none() {
            prog.timed(10_000, 1);
        }
    }
}
