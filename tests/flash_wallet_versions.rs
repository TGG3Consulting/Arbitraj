//! Файл: tests/flash_wallet_versions.rs
//! Что делает: решение 579, этап 4 (К-1 критики записей; core/cycle_loan_wallet.rs) — выбор кошелька кругу займа при
//! заёмщиках разных версий на настоящих ядре, адаптере bsc_dex и ВШИТЫХ записях живой симуляции BSC, без узла: кредиторы
//! и их приём берутся из tests/data/flash_v1_bsc_live_2026-12-23_usd/summary.json. Записи v4 нет — её кошелёк не принят; v5 и v7 вшиты:
//! - v5 или v7 вперемешку с v4, список в обе стороны — берётся принятый; он занят — пропуск кандидата, а не чужой кошелёк;
//! - v5 и v7 вместе — приняты оба, берётся первый по списку;
//! - кредитор не принят ни для одной версии, либо приняты только без заёмщика — причина с именем и версией каждого;
//! - одна версия на всех и режим кошелька — тот же ответ, что у cycle_wallets::pick_for.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::core::{cycle_loan_wallet, cycle_wallets}, arb::venues::bsc_dex::BscDex.

mod route_common;

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::core::cycle_loan_wallet::pick;
use arb::core::cycle_wallets::{ALL_BUSY, Skip, claim, pick_for};
use arb::core::deps::Deps;
use arb::core::engine::Core;
use arb::core::types::{DexCycle, FlashInfo, VenueId};
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::accounts::ROW_DEX_DEX;
use arb::storage::db::Db;
use arb::venues::bsc_dex::BscDex;

const B: &str = "0x00000000000000000000000000000000000000b1";
const X: &str = "0x00000000000000000000000000000000000000e1";

/// Ядро с настоящим адаптером bsc_dex и двумя кошельками «DEX ↔ DEX»: «Первый» (w1), «Второй» (w2).
async fn setup() -> (Core, VenueId) {
    let c = route_common::ctx().await;
    let (settings, journal, vault) = (c.settings.clone(), c.journal.clone(), c.vault.clone());
    let gw = Registry::new();
    gw.register(Arc::new(BscDex::new(c))).await;
    let id = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let dir = std::env::temp_dir().join(format!("arb-loan-wallet-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (changes, _) = broadcast::channel(64);
    let notifier =
        Notifier { http: reqwest::Client::new(), settings: settings.clone(), vault, journal: journal.clone() };
    let db = Db::open(&dir.join("state.sqlite")).unwrap();
    let deps = Deps { gw, settings, journal, notifier, db, changes, buffer: 64, data_dir: dir };
    let core = Core::start(deps).await;
    let a = core.inner.deps.settings.accounts();
    for (id, name) in [("w1", "Первый"), ("w2", "Второй")] {
        a.add(id, name, &format!("dex_key_{id}"), &format!("bsc_dex:{id}"), "тест").await.unwrap();
    }
    let row = a.row_key(ROW_DEX_DEX, "bsc_dex").into_owned();
    a.list_set(&row, vec!["w1".into(), "w2".into()], "тест").await.unwrap();
    (core, VenueId("bsc_dex".into()))
}

/// Сверенные заёмщики версий (w1, w2); None — без заёмщика.
async fn versions(core: &Core, v: [Option<&str>; 2]) {
    let a = core.inner.deps.settings.accounts();
    for (w, ver) in ["w1", "w2"].into_iter().zip(v) {
        a.set_borrower("bsc_dex", w, ver.map(|_| B.to_string()), "тест").await.unwrap();
        let checked = (ver.map(|_| X.to_string()), ver.map(str::to_string));
        a.set_borrower_checked("bsc_dex", w, B, checked, "тест").await.unwrap();
    }
}

/// Кредитор записи BSC: принятый (вид) или нет.
fn lender(kind: &str, accepted: bool) -> String {
    let text = std::fs::read_to_string("tests/data/flash_v1_bsc_live_2026-12-23_usd/summary.json").unwrap();
    let s: Value = serde_json::from_str(&text).unwrap();
    let all = s["cases"].as_array().unwrap();
    let c = all.iter().find(|c| c["lender"].as_str().unwrap().starts_with(kind)).unwrap();
    assert_eq!(c["ok"], accepted, "{kind}");
    c["lender"].as_str().unwrap().to_string()
}

/// Круг без шагов (правило пулов не участвует): займ у кредитора или режим кошелька.
fn circle(lender: Option<String>) -> DexCycle {
    let mut c: DexCycle = serde_json::from_value(json!({
        "venue": "bsc_dex", "base": "0x55d398326f99059fF775485246999027B3197955", "base_ticker": "USDT",
        "input": "1", "output": "1", "gross_profit": "0", "gas_units": 0, "gas_bnb": "0", "tip_bnb": "0",
        "bnb_cost": "0", "bnb_cost_in_base": null, "net_profit": null, "hops": [], "executable": true,
        "exec_note": null, "block": 0
    }))
    .unwrap();
    c.flash = lender.map(|lender| FlashInfo { lender, fee_base: Default::default() });
    c
}

/// Ответ выбора одной строкой: «ok w1», «next …», «stop …».
fn text(r: Result<arb::core::types::DexAccountId, Skip>) -> String {
    match r {
        Ok(w) => format!("ok {}", w.0),
        Err(Skip::Next(t)) => format!("next {t}"),
        Err(Skip::Stop(t)) => format!("stop {t}"),
    }
}

#[tokio::test]
async fn mixed_versions_take_the_accepted_wallet() {
    let (core, v) = setup().await;
    let (there, back) = (["w1".to_string(), "w2".to_string()], ["w2".to_string(), "w1".to_string()]);
    let c = circle(Some(lender("aave_v3 ", true)));
    for (vers, want, bad) in [(["v4", "v5"], "w2", "Первый"), (["v7", "v4"], "w1", "Второй")] {
        versions(&core, vers.map(Some)).await;
        for list in [&there, &back] {
            assert_eq!(text(pick(&core, &v, &c, list).await), format!("ok {want}"), "{vers:?}, {list:?}");
            // Принятый занят, не принятый свободен: круг не уходит чужому кошельку, проход идёт к следующему кандидату.
            let busy = claim(&core, &v, want, Vec::new(), "цикл").unwrap();
            let t = text(pick(&core, &v, &c, list).await);
            assert!(t.starts_with("next ") && t.contains(ALL_BUSY), "{t}");
            assert!(t.contains(bad) && t.contains("v4") && t.contains("кредитор не принят записью"), "{t}");
            // Заняты оба — выход из прохода, как раньше.
            let other = if want == "w1" { "w2" } else { "w1" };
            let both = claim(&core, &v, other, Vec::new(), "цикл").unwrap();
            assert_eq!(text(pick(&core, &v, &c, list).await), format!("stop {ALL_BUSY}"));
            drop((busy, both));
        }
    }
    // Переход v5 → v7: у обеих версий есть запись — порядок списка, как при одной версии.
    versions(&core, [Some("v5"), Some("v7")]).await;
    assert_eq!(text(pick(&core, &v, &c, &there).await), "ok w1");
    assert_eq!(text(pick(&core, &v, &c, &back).await), "ok w2");
}

#[tokio::test]
async fn no_accepted_wallet_names_wallet_and_version() {
    let (core, v) = setup().await;
    let list = ["w1".to_string(), "w2".to_string()];
    versions(&core, [Some("v5"), Some("v7")]).await;
    let t = text(pick(&core, &v, &circle(Some(lender("morpho_blue ", false))), &list).await);
    assert!(t.starts_with("next "), "{t}");
    for part in ["morpho_blue", "«Первый» (заёмщик v5)", "«Второй» (заёмщик v7)", "кредитор не принят записью"] {
        assert!(t.contains(part), "{part}: {t}");
    }
}

#[tokio::test]
async fn same_version_or_wallet_mode_is_as_before() {
    let (core, v) = setup().await;
    let list = ["w1".to_string(), "w2".to_string()];
    let loan = |k, ok| circle(Some(lender(k, ok)));
    for vers in [[Some("v5"); 2], [Some("v7"); 2], [Some("v7"), None], [None, Some("v5")], [None, None]] {
        versions(&core, vers).await;
        for c in [loan("aave_v3 ", true), loan("morpho_blue ", false), circle(None)] {
            let old = text(pick_for(&core, &v, &c, &list));
            assert_eq!(text(pick(&core, &v, &c, &list).await), old, "{vers:?}, займ {:?}", c.flash);
        }
    }
    // Смешанные версии, режим кошелька: займа нет — приёмку не спрашивают.
    versions(&core, [Some("v7"), Some("v5")]).await;
    let c = circle(None);
    assert_eq!(text(pick(&core, &v, &c, &list).await), text(pick_for(&core, &v, &c, &list)));
}
