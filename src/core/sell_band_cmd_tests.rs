//! Файл: core/sell_band_cmd_tests.rs
//! Что делает: решение 521, перенос в линию 1218 (судья 18.12, Н7) — у manual.market_loss_slack_pp нет значения по
//! умолчанию: «Да, продать по рынку» при незаданной настройке ордер не шлёт — тикет снят, ответ с причиной, исходная
//! кнопка не запускается (release коридора не вызывается). Механизм (тикет из кода, не из записи): проверено только
//! тестами, теоретически.
//! Кто вызывает: cargo test. От чего зависит: test_core.rs, sell_band_cmd.rs. Моков нет.

use super::*;
use crate::settings::scope::Scope;
use serde_json::json;

#[tokio::test]
async fn confirm_without_slack_setting_sends_no_order_and_drops_ticket() {
    let path = std::env::temp_dir().join(format!("arb-sell-band-slack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let core = super::super::test_core::open(&path).await;
    let s = &core.inner.deps.settings;
    s.set("notify.dialog_ttl_s", Scope::Global, Some(json!(60)), "тест").await.unwrap();
    let key = "htx:4STOCK:н7";
    let t = Ticket { key: key.into(), loss_pct: Decimal::ONE, text: ASK.into(), born: Some(Instant::now()), cash: Cash::Base };
    lock(&TICKETS).insert(key.into(), t);
    let a = ManualAction::SellBandConfirm { key: key.into() };
    let r = command(&core, &a, "тест").await.unwrap();
    assert_eq!(r, Err(no_slack()), "без допуска — отказ с причиной, ордера нет");
    assert!(tickets().iter().all(|t| t.key != key), "тикет снят");
    let again = command(&core, &a, "тест").await.unwrap();
    assert_eq!(again, Err(gone(key)), "второе «Да» — уже разрешилось");
    let _ = std::fs::remove_dir_all(&path);
}
