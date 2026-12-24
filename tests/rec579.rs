//! Файл: tests/rec579.rs
//! Что делает: решение 579, этап 2 — бинарник записи п. 5б (проект рев.6, заметки судьи — nocex/design.md §11; Р4-Б2,
//! Р5-Б2, Р5-Н1, Р6-Н1). Собирается только с фичей `rec579` (`cargo test --features rec579 --test rec579 --no-run`),
//! запускается вручную на сервере: `timeout 1500 nice -n 19 ionice -c3 ./rec579 --ignored --exact rec579 --nocapture`.
//! - узел — только через свой прокси (rec579_parts/proxy.rs): перечень методов чтения, ≤ 5 запросов/с, отказ — без
//!   обращения к узлу;
//! - сеть — только узел: временная SQLite в /tmp/rec579, ключи сценария — по белому списку (rec579_parts/keys.rs),
//!   проверка базы до первого запроса (rec579_parts/setup.rs); в начале вывода — sha256 сценария и его ключи;
//!   ни каналов отправки, ни Telegram, ни бирж; хранилище секретов пустое;
//! - без ключей: адрес кошелька «только для чтения» (bd/wallet/signer_watch.rs) — подписи нет;
//! - сценарий Т1а и Т6 до dex_convert_quote (rec579_parts/scenario.rs);
//! - решение 616: недостающие настройки — списком сразу (waits.rs REQUIRED), ожидание настройки по ходу — остановка
//!   со списком (waits.rs), а не 900 с простоя;
//! - вывод: итоги шагов, счётчик методов и отказов, путь raw.jsonl и его sha256.
//!
//! Переменные: ARB_REC_NODE, ARB_REC_WALLET, ARB_REC_PLACE, ARB_REC_SCENARIO (см. rec579_parts/setup.rs).
//! Кто вызывает: человек / серверный ИИ по п. 5б (промпт выдаёт судья).
//! От чего зависит: arb (venues::bsc_dex, settings, storage), rec579_parts/{keys, proxy, setup, scenario, waits}.rs.
#![cfg(feature = "rec579")]

#[path = "rec579_parts/keys.rs"]
mod keys;
#[path = "rec579_parts/proxy.rs"]
mod proxy;
#[path = "rec579_parts/scenario.rs"]
mod scenario;
#[path = "rec579_parts/setup.rs"]
mod setup;
#[path = "rec579_parts/waits.rs"]
mod waits;

use std::sync::Arc;

use sha2::{Digest, Sha256};

use arb::gateway::contract::VenueKind;
use arb::venues::bsc_dex::BscDex;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "запись на сервере по п. 5б: переменные ARB_REC_*"]
async fn rec579() {
    let e = setup::env();
    println!("сценарий: sha256 {}", e.scenario_sha256);
    for k in e.scenario["settings"].as_array().into_iter().flatten() {
        println!(
            "  ключ сценария: {} [{}] = {}",
            k["name"], k["scope"], k["value"]
        );
    }
    let dir = std::path::Path::new(setup::DIR);
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    arb::venues::bsc_dex::wallet::signer_watch::set(e.wallet);
    let raw = dir.join("raw.jsonl");
    let (rec, url) = proxy::serve(e.node.clone(), &raw).await;
    println!(
        "прокси: {url}; методы: {}; предел {} запр./с",
        proxy::METHODS.join(", "),
        proxy::RPS
    );
    let (ctx, seen) = setup::ctx(&e, &url).await;
    tokio::spawn(waits::watch(seen, e.scenario.clone()));
    ctx.settings
        .venue_kinds()
        .set([(e.place.to_string(), VenueKind::Dex)]);
    let v = Arc::new(BscDex::new(ctx));
    let poll_ms = e.scenario["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|k| k["name"] == "bsc.blocks_poll_ms")
        .and_then(|k| k["value"].as_u64())
        .expect("в сценарии нет bsc.blocks_poll_ms (Т1а)");
    scenario::run(v, &rec, &e.scenario, poll_ms).await;
    println!("методы узла: {:?}", rec.counts.lock().unwrap());
    println!(
        "отказы (вне перечня, без обращения к узлу): {:?}",
        rec.refused.lock().unwrap()
    );
    println!(
        "наибольшее ожидание шлюза темпа: {} мс",
        rec.max_wait_ms.lock().unwrap()
    );
    let bytes = std::fs::read(&raw).unwrap();
    println!(
        "raw: {} — {} байт, sha256 {}",
        raw.display(),
        bytes.len(),
        hex::encode(Sha256::digest(&bytes))
    );
}
