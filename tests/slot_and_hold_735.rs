//! Файл: tests/slot_and_hold_735.rs
//! Что проверяет: решение 735 —
//! - слот следующего блока уже начался: закрытая покупка уходит ещё и на блок дальше, байты те же; не начался — только на
//!   следующий, как раньше (tests/private_buy_send_627.rs);
//! - signal.min_hold_ms пары «площадка + тип направления» сильнее площадки DEX и действует только на свою пару; не задана —
//!   чтение прежнее; тип «биржа ↔ биржа» не принимается.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::core::signal, arb::settings. Настройки: числа сцены.

mod private_buy_common;

use std::collections::BTreeSet;

use serde_json::json;

use arb::core::signal::Params;
use arb::core::types::{Side, VenueId};
use arb::settings::scope::Scope;
use arb::settings::venue_dir::{DirKind, VenueDir};
use arb::venues::bsc_dex::node::head_age::BlockTime;
use private_buy_common::{HEAD, builders_on, posts_until, raw_of, swap};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_purchase_also_targets_the_block_after_next() {
    let (w, env, nonces) = builders_on("slot-735").await;
    let secs = u64::try_from(chrono::Utc::now().timestamp()).unwrap() - 14;
    env.heads.remember_time(HEAD, BlockTime { secs, millis: secs * 1000 });
    swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    let sent = posts_until(&w, 10).await;
    let blocks: BTreeSet<_> = sent.iter().map(|(_, b)| b["params"][0]["blockNumber"].as_str().unwrap().to_string()).collect();
    assert_eq!(blocks, BTreeSet::from([format!("{:#x}", HEAD + 1), format!("{:#x}", HEAD + 2)]));
    let raws: BTreeSet<_> = sent.iter().map(|(_, b)| raw_of(b)).collect();
    assert_eq!(raws.len(), 1, "подпись одна на все блоки");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hold_of_the_direction_is_stronger_than_the_place() {
    let (_, env, _) = builders_on("hold-735").await;
    let s = &env.ctx.settings;
    let put = |name: &'static str, scope: Scope, v: serde_json::Value| async move { s.set(name, scope, Some(v), "тест").await };
    put("signal.min_hold_ms", Scope::Global, json!(500)).await.unwrap();
    put("signal.min_hold_updates", Scope::Global, json!(1)).await.unwrap();
    put("signal.anomaly_spread_pct", Scope::Global, json!("1000")).await.unwrap();
    let dex = VenueId("eth_dex".into());
    let hold = |venue: &str, kind: DirKind| Params::read_at(s, Some(&dex), Some(VenueDir { venue, kind })).map(|p| p.hold_ms);
    assert_eq!(hold("binance", DirKind::CexToDex), Ok(500));
    put("signal.min_hold_ms", Scope::Venue("eth_dex".into()), json!(0)).await.unwrap();
    assert_eq!(hold("binance", DirKind::CexToDex), Ok(0));
    put("signal.min_hold_ms", Scope::VenueDir("binance:cex_dex".into()), json!(40_000)).await.unwrap();
    assert_eq!(hold("binance", DirKind::CexToDex), Ok(40_000));
    assert_eq!(hold("binance", DirKind::DexToCex), Ok(0));
    assert_eq!(hold("mexc", DirKind::CexToDex), Ok(0));
    assert_eq!(Params::read_at(s, Some(&dex), None).map(|p| p.hold_ms), Ok(0));
    assert!(put("signal.min_hold_ms", Scope::VenueDir("binance:cex_cex".into()), json!(1)).await.is_err());
}
