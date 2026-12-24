//! Файл: core/dexdex_flash_tests.rs
//! Что проверяет: этап 6 DEX↔DEX (решения 566, 571, 573) на записанной сделке инцидента 04.12.2026
//! (tests/data/restart_filled_2026-12-04/deal_DOS.json: площадка bsc_dex, монета DOS с адресом, кошелёк сделки):
//! - суд Р6 (review-3, небл.): все кошельки списка на паузе — причина pick_for настоящая (пауза), а не «все заняты»;
//!   один кошелёк в полёте, второй на паузе — «все заняты» (cycle_wallets.rs);
//! - Б3 в обе стороны (accounts_borrower_map): заёмщика не записать кошельку, привязанному к строке биржи; кошелёк с
//!   заёмщиком не привязать к строке биржи; «допущен» (borrower_ok) — только после сверки (исполнитель и версия);
//! - Я4 у обмена выручки (review-3, небл.): оценка резерва — в плане сделки обмена до записи (cycle_hooks::persisted),
//!   при загрузке учёта резерв восстанавливается (day_reserve::restore);
//! - З3 (этап 5): кошельку с допущенным заёмщиком — только сигналы займа (pick_for), обмен выручки с него — можно.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: test_core.rs, cycle_wallets.rs, cycle_errors.rs, cycle_hooks.rs, day_reserve.rs,
//! settings/accounts/edit_flash.rs.

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::deal::Deal;
use crate::core::types::{DexAccountId, DexCycle, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::settings::accounts::ROW_DEX_DEX;
use crate::settings::value::Scope;

use super::cycle_wallets::{ALL_BUSY, Skip};

pub(super) async fn core(tag: &str) -> crate::core::engine::Core {
    let path = std::env::temp_dir().join(format!(
        "arb-dexdex6-{tag}-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    crate::core::test_core::open(&path).await
}

/// Сделка из записи инцидента (как dexdex_core_tests.rs).
pub(super) fn dos() -> Deal {
    let raw = std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["plan_profit_usd"] = json!("0");
    serde_json::from_value(v).unwrap()
}

/// Цикл на монете записи (площадка и адрес — из сделки; шагов нет — правило пулов не срабатывает).
pub(super) fn cycle_of(d: &Deal) -> DexCycle {
    serde_json::from_value(json!({
        "venue": "bsc_dex", "base": d.direction.asset.contract, "base_ticker": d.direction.asset.ticker,
        "input": "1", "output": "1", "gross_profit": "0", "gas_units": 0, "gas_bnb": "0", "tip_bnb": "0",
        "bnb_cost": "0", "bnb_cost_in_base": null, "net_profit": null, "hops": [], "executable": true,
        "exec_note": null, "block": 0
    }))
    .unwrap()
}

/// Два кошелька в списке строки DEX ↔ DEX площадки. Возвращает: площадку.
pub(super) async fn two(core: &crate::core::engine::Core) -> VenueId {
    let a = core.inner.deps.settings.accounts();
    for id in ["w1", "w2"] {
        a.add(id, id, &format!("dex_key_{id}"), &format!("bsc_dex:{id}"), "тест").await.unwrap();
    }
    let row = a.row_key(ROW_DEX_DEX, "bsc_dex").into_owned();
    a.list_set(&row, vec!["w1".into(), "w2".into()], "тест").await.unwrap();
    VenueId("bsc_dex".into())
}

#[tokio::test]
async fn pick_for_reports_pause_not_all_busy() {
    let core = core("r6").await;
    let v = two(&core).await;
    let s = core.inner.deps.settings.clone();
    s.set("risk.max_errors_in_row", Scope::Venue(v.0.clone()), Some(json!(1)), "тест").await.unwrap();
    let d = dos();
    let e = GatewayError::new(ErrorCode::SwapReverted, Some(v.clone()), "откат в блоке");
    for id in ["w1", "w2"] {
        let mut x = d.clone();
        x.dex_account = Some(DexAccountId(id.into()));
        x.direction.buy_on = v.clone();
        x.direction.sell_on = v.clone();
        super::cycle_errors::on_failed(&core, &x, "k", &e).await;
    }
    let c = cycle_of(&d);
    let list = super::cycle_wallets::list(&core, &v);
    assert_eq!(list, vec!["w1".to_string(), "w2".to_string()]);
    match super::cycle_wallets::pick_for(&core, &v, &c, &list) {
        Err(Skip::Stop(why)) => assert_ne!(why, ALL_BUSY, "оба на паузе — настоящая причина: {why}"),
        _ => panic!("оба на паузе — кандидат не идёт"),
    }
    // Решение 620 (К26): экран циклов — та же причина, кошелька нет.
    let seen = super::cycle_wallets_view::expected(&core, &c);
    assert!(seen.name.is_none() && seen.why.is_some_and(|w| w != ALL_BUSY));
    crate::core::engine::lk(&core.inner.cycles.busy.0).wallets.insert((v.clone(), "w1".into()), "цикл");
    match super::cycle_wallets::pick_for(&core, &v, &c, &list) {
        Err(Skip::Stop(why)) => assert_eq!(why, ALL_BUSY),
        _ => panic!("один в полёте, второй на паузе — все заняты"),
    }
}

/// Решение 627 (Р8): невход закрытого круга — не ошибка подряд, но пауза круга (К13); такой же невход вне строителей считается, как раньше.
#[tokio::test]
async fn a_missed_private_cycle_is_not_an_error_in_a_row() {
    let core = core("p8").await;
    core.inner.deps.settings.set("signal.route_cooldown_s", Scope::Global, Some(json!(60)), "тест").await.unwrap();
    let v = VenueId("eth_dex".into());
    let mut d = dos();
    d.dex_account = Some(DexAccountId("w1".into()));
    (d.direction.buy_on, d.direction.sell_on) = (v.clone(), v.clone());
    let row = |ch: &str| json!({"hash": alloy_primitives::B256::ZERO, "nonce": 7, "channels": [ch], "method": "Bundle", "outcome": "NotIncluded"});
    for (ch, n) in [("eth_titan", 0), ("ethereum_public", 1), ("eth_eureka", 1)] {
        let tx = serde_json::from_value(row(ch)).unwrap();
        let e = GatewayError::new(ErrorCode::TxNotIncluded, Some(v.clone()), "не вошла").with_tx(tx);
        super::cycle_errors::on_failed(&core, &d, ch, &e).await;
        assert_eq!(super::cycle_errors::count(&core, &v, "w1"), n, "{ch}");
        assert_eq!(super::cycle_pause::left(&core, ch).is_some(), ch != "ethereum_public", "{ch}");
    }
}

#[tokio::test]
async fn accounts_borrower_map_both_sides() {
    let core = core("b3").await;
    let v = two(&core).await;
    let a = core.inner.deps.settings.accounts();
    let b = "0x00000000000000000000000000000000000000b1";
    a.add("w3", "w3", "dex_key_w3", "bsc_dex:w3", "тест").await.unwrap();
    let cex = a.row_key("mexc", "bsc_dex").into_owned();
    a.map_set(&cex, Some("w3"), "тест").await.unwrap();
    let e = a.set_borrower("bsc_dex", "w3", Some(b.into()), "тест").await.unwrap_err();
    assert!(e.to_string().contains("Б3"), "{e}");
    a.set_borrower("bsc_dex", "w1", Some(b.into()), "тест").await.unwrap();
    assert!(!super::cycle_wallets::borrower_ok(&core, &v, "w1"), "не сверен — не допущен");
    let x = "0x00000000000000000000000000000000000000e1";
    a.set_borrower_checked("bsc_dex", "w1", b, (Some(x.into()), Some("v6".into())), "тест").await.unwrap();
    assert!(super::cycle_wallets::borrower_ok(&core, &v, "w1"));
    assert!(!super::cycle_wallets::borrower_ok(&core, &v, "w2"));
    let e = a.map_set(&cex, Some("w1"), "тест").await.unwrap_err();
    assert!(e.to_string().contains("заёмщик FlashCycle"), "{e}");
    // Сверка другого адреса не меняет запись; снятие — не допущен.
    a.set_borrower_checked("bsc_dex", "w1", "0x00000000000000000000000000000000000000b2", (None, None), "тест").await.unwrap();
    assert!(super::cycle_wallets::borrower_ok(&core, &v, "w1"));
    a.set_borrower("bsc_dex", "w1", None, "тест").await.unwrap();
    assert!(!super::cycle_wallets::borrower_ok(&core, &v, "w1"));
}

#[tokio::test]
async fn convert_reserve_survives_restart() {
    let core = core("conv").await;
    let s = core.inner.deps.settings.clone();
    s.set("risk.max_daily_loss_usd", Scope::Global, Some(json!("10")), "тест").await.unwrap();
    let mut d = dos();
    d.plan = json!({"convert": {"q": "1"}});
    let pair = super::day_pair::of_direction(&core, &d.direction);
    super::day_reserve::take(&core, &d.id, &pair, Decimal::new(5, 1)).unwrap();
    let f = super::cycle_hooks::persisted(&core, &mut d, Box::new(|_: &crate::gateway::cycle_guard::SpendIn| Ok(())));
    drop(f);
    let w = d.plan.get(super::day_reserve::PLAN_FIELD).cloned();
    assert_eq!(w, Some(json!(Decimal::new(5, 1))), "оценка резерва — в плане до записи");
    super::day_reserve::free(&core, &d.id);
    assert_eq!(super::day_reserve::held(&core, &d.id), None);
    crate::core::ledger::save(&core, &d).await;
    super::day_reserve::restore(&core, &d);
    assert_eq!(super::day_reserve::held(&core, &d.id), Some(Decimal::new(5, 1)), "резерв восстановлен при загрузке");
}

/// З3 (этап 5): кошельку с допущенным заёмщиком — только сигналы займа; без заёмщика — только режима кошелька;
/// обмен выручки (free без режима) с кошелька с заёмщиком не запрещён.
#[tokio::test]
async fn z3_wallet_with_borrower_takes_only_flash() {
    let core = core("z3").await;
    let v = two(&core).await;
    let a = core.inner.deps.settings.accounts();
    let (b, x) = ("0x00000000000000000000000000000000000000b1", "0x00000000000000000000000000000000000000e1");
    a.set_borrower("bsc_dex", "w1", Some(b.into()), "тест").await.unwrap();
    a.set_borrower_checked("bsc_dex", "w1", b, (Some(x.into()), Some("v6".into())), "тест").await.unwrap();
    let list = super::cycle_wallets::list(&core, &v);
    let mut c = cycle_of(&dos());
    match super::cycle_wallets::pick_for(&core, &v, &c, &list) {
        Ok(w) => assert_eq!(w.0, "w2", "цикл режима кошелька ушёл кошельку с заёмщиком"),
        Err(_) => panic!("w2 свободен для режима кошелька"),
    }
    let named = |n: &str| super::cycle_wallets_view::CycleWallet { name: Some(n.into()), why: None };
    assert_eq!(super::cycle_wallets_view::expected(&core, &c), named("w2")); // решение 620: экран циклов
    c.flash = Some(crate::core::types::FlashInfo { lender: "aave_v3 0x01".into(), fee_base: Decimal::ZERO });
    match super::cycle_wallets::pick_for(&core, &v, &c, &list) {
        Ok(w) => assert_eq!(w.0, "w1", "цикл займа не у кошелька с заёмщиком"),
        Err(_) => panic!("w1 с заёмщиком свободен для займа"),
    }
    assert_eq!(super::cycle_wallets_view::expected(&core, &c), named("w1"));
    assert!(super::cycle_wallets::free(&core, &v, "w1", false), "обмен выручки с кошелька с заёмщиком запрещён");
    a.set_borrower("bsc_dex", "w2", Some(b.into()), "тест").await.unwrap();
    a.set_borrower_checked("bsc_dex", "w2", b, (Some(x.into()), Some("v6".into())), "тест").await.unwrap();
    c.flash = None;
    match super::cycle_wallets::pick_for(&core, &v, &c, &list) {
        Err(Skip::Next(why)) => assert_eq!(why, super::cycle_wallets::ONLY_FLASH),
        _ => panic!("у всех заёмщик — режим кошелька не берёт ни один, следующий кандидат"),
    }
}
