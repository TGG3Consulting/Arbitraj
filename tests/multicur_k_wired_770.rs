//! Файл: tests/multicur_k_wired_770.rs
//! Что проверяет: решение 770, П1.2 — путь K целиком на настоящем BingX: кадр пары обмена → адаптер → ядро → задача K → цена второй пары в валюте
//! сети. Ловит «написал, но не подключил». И биржу без пары обмена: K нет, причина названа один раз.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_wired_common, tests/data/swap_quotes_2026-12-29, arb::core.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;
mod multicur_registry_common;
mod multicur_wired_common;

use arb::api::quote_k::rows;
use arb::core::cash_rate::now;
use arb::core::cash_unit::to_unit;
use arb::core::types::Side;
use arb::storage::journal::Level;
use multicur_pairs_common::{BASE, named, row, swap_row};
use multicur_registry_common::v;
use multicur_wired_common::{list, until, wired};
use rust_decimal::Decimal;
use serde_json::json;

/// Середина записанного стакана USDC-USDT BingX: покупатель 1.00081, продавец 1.00083.
fn k() -> Decimal {
    "1.00082".parse().unwrap()
}

#[tokio::test]
async fn frame_to_price() {
    let pairs = vec![row("bingx", "LINK", "USDT"), row("bingx", "LINK", "USDC"), swap_row("bingx")];
    let (core, s) = wired("k-price", "USDT", pairs).await;
    assert!(rows(&core).is_empty(), "без списка валют K нет");
    list(&s, json!(["USDT", "USDC"])).await;
    let best = |cash| arb::core::ask::own_best(&core.inner.market.read().unwrap(), &v("bingx"), "LINK", &cash, Side::Sell);
    until("K и стаканы", &s, || now(&core, "USDT").ratio(&v("bingx"), "USDC").is_ok() && best(named("USDC")).is_some() && best(BASE).is_some()).await;
    let (usdc, usdt) = (best(named("USDC")).unwrap().get(), best(BASE).unwrap().get());
    assert_eq!(to_unit(usdc, &v("bingx"), "USDC", &now(&core, "USDT")), Ok(usdc * k()));
    assert_eq!(to_unit(usdt, &v("bingx"), "USDT", &now(&core, "USDT")), Ok(usdt));
    // Валюта сети USDC: пересчитывается цена к USDT.
    assert_eq!(to_unit(usdt, &v("bingx"), "USDT", &now(&core, "USDC")), Ok(usdt * (Decimal::ONE / k())));
    let got = rows(&core);
    assert_eq!((&got[0]["venue"], &got[0]["manual"], &got[0]["refresh_s"]), (&json!("bingx"), &json!(false), &json!(10800)));
    let rate = &got[0]["rates"][0];
    assert_eq!((&rate["cur"], &rate["from"], &rate["why"]), (&json!("USDC"), &json!("стакан USDC/USDT"), &json!(null)));
    assert_eq!(serde_json::from_value::<Decimal>(rate["k"].clone()).unwrap(), k());
}

#[tokio::test]
async fn no_swap_pair_is_told_once() {
    let (core, s) = wired("k-no-pair", "USDT", vec![row("bingx", "LINK", "USDT"), row("bingx", "LINK", "USDC")]).await;
    list(&s, json!(["USDT", "USDC"])).await;
    until("причина", &s, || !core.inner.cash_rates.whys().is_empty()).await;
    let got = rows(&core);
    let rate = &got[0]["rates"][0];
    assert_eq!((&rate["k"], &rate["why"]), (&json!(null), &json!("пары USDC/USDT у биржи нет, задайте K вручную")));
    // Справочник пересобран ещё раз — та же причина второй раз не пишется.
    for _ in 0..3 {
        arb::core::rebuild::rebuild(&core).await;
        // Задача K успевает на толчок ответить.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    s.e.journal.flushed().await;
    let all = s.e.journal.list(500, None).await.unwrap();
    let told: Vec<_> = all.iter().filter(|e| e.kind == "core.quote_k").collect();
    assert!(told.len() == 1 && told[0].level == Level::Warn, "{told:?}");
}

/// Критик О4/О5, О2: список валют убрали и вернули. Прежняя метка «ответ о парах уже здесь» снята вместе с набором, поэтому до новой подписки
/// задача ждёт, а не просит человека вписать K для пары, которая у биржи есть.
#[tokio::test]
async fn list_removed_and_returned_does_not_claim_missing_pair() {
    let (core, s) = wired("k-back", "USDT", vec![row("bingx", "LINK", "USDT"), row("bingx", "LINK", "USDC"), swap_row("bingx")]).await;
    list(&s, json!(["USDT", "USDC"])).await;
    let k_now = || now(&core, "USDT").ratio(&v("bingx"), "USDC").is_ok();
    let marked = || core.inner.market.read().unwrap().listed(&v("bingx"), "USDC");
    until("K", &s, || k_now() && marked()).await;
    // Галочка сбрасывает срок: K нужен сразу, как вернётся список.
    s.set("venue.quote_k", json!(["USDC 0.9"])).await;
    s.set("venue.quote_k_manual", json!(true)).await;
    until("число человека", &s, || rows(&core)[0]["rates"][0]["manual"] == json!(true)).await;
    s.e.settings.set("venue.quote_list", arb::settings::scope::Scope::Venue("bingx".into()), None, "тест").await.unwrap();
    until("метка снята", &s, || !marked()).await;
    s.set("venue.quote_k_manual", json!(false)).await;
    list(&s, json!(["USDT", "USDC"])).await;
    until("снова K", &s, || k_now() && marked()).await;
    s.e.journal.flushed().await;
    let all = s.e.journal.list(1000, None).await.unwrap();
    assert!(!all.iter().any(|e| e.message.contains("у биржи нет, задайте")), "ложное «пары нет»");
}
