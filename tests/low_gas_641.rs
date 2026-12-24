//! Файл: tests/low_gas_641.rs
//! Что проверяет: решение 641 — «мало монеты газа» (risk.low_bnb) уходит один раз на нехватку кошелька (сцена —
//! tests/low_gas_common):
//! - десятки отказов подряд — одно сообщение с именем кошелька; остаток потрачен дальше — второго нет; другой кошелёк — своё;
//! - газ пополнен (это увидела сверка) и снова кончился — ещё одно;
//! - сообщение ждало темпа чата, а запас изменён или газ пополнен — не уходит; новая нехватка — уходит;
//! - причина не про остаток — одно до сверки; сбой Telegram — следующий отказ говорит снова.
//!
//! Полная очередь уведомлений и занятая очередь узла — tests/low_gas_busy_641.rs. Кто вызывает: cargo test.
//! От чего зависит: tests/{low_gas_common, bot_api_613_common}, arb::settings.

mod bot_api_613_common;
mod low_gas_common;

use std::time::Duration;

use serde_json::json;

use arb::settings::scope::Scope;
use low_gas_common::start;

#[tokio::test]
async fn one_notice_per_wallet_and_shortage() {
    let b = start("once", "0.005").await;
    b.put(0, "0.005027");
    b.put(1, "1");
    for i in 1..=40 {
        b.refuse("0.005027", "0.005", &format!("0.0000{}", 95 + i % 4)).await;
    }
    b.expect(1, "сорок отказов — одно").await;
    assert!(b.told()[0].contains("Кошелёк w1"), "{:?}", b.told());
    // Остаток ушёл ниже — та же нехватка.
    b.put(0, "0.004");
    b.refuse("0.004", "0.005", "0.0001").await;
    b.refuse("0.004", "0.005", "0.0002").await;
    b.expect(1, "нехватка та же").await;
    // Второй кошелёк — своё сообщение.
    b.put(1, "0.0031");
    b.refuse("0.0031", "0.005", "0.0001").await;
    b.expect(2, "другой кошелёк").await;
    assert!(b.told()[1].contains("Кошелёк w2"), "{:?}", b.told());
    // Сверка видит ту же нехватку — молчит; пополнен и снова кончился — ещё одно.
    assert!(b.round(0, "0.004").is_err());
    b.expect(2, "сверка о том же").await;
    assert_eq!(b.round(0, "0.02"), Ok(()));
    b.put(0, "0.0049");
    b.refuse("0.0049", "0.005", "0.0001").await;
    b.expect(3, "хватало и снова не хватило").await;
}

#[tokio::test]
async fn a_waiting_notice_that_became_wrong_is_not_sent() {
    let b = start("late", "0.005").await;
    b.set("notify.chat_min_interval_ms", Scope::Global, json!(2000)).await;
    let dex = || Scope::Venue("bsc_dex".into());
    // Чат занят: наше сообщение ждёт темпа.
    let busy = async || {
        b.core.inner.deps.notify("risk.stop", Some("bsc_dex"), "другое сообщение").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    b.put(0, "0.004");
    busy().await;
    b.refuse("0.004", "0.005", "0.0001").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.set("risk.min_bnb_balance", dex(), json!("0.001")).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    b.expect(0, "запас исправлен, пока ждало").await;

    b.set("risk.min_bnb_balance", dex(), json!("0.005")).await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    busy().await;
    b.refuse("0.004", "0.005", "0.0001").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.put(0, "0.5");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    b.expect(0, "газ пополнен, пока ждало").await;

    // Неотправленное — не «сказано»: новая нехватка уходит. Устаревший отказ (остаток уже другой) — нет.
    b.refuse("0.004", "0.005", "0.0001").await;
    b.put(0, "0.0045");
    b.refuse("0.0045", "0.005", "0.0001").await;
    b.expect(1, "новая нехватка").await;
    assert!(b.told()[0].contains("0.0045"), "{:?}", b.told());
}

#[tokio::test]
async fn other_reasons_and_a_lost_notice() {
    let b = start("other", "0.005").await;
    for i in 0..10 {
        b.say(&format!("bsc_dex: балансы: узел не ответил за {i} мс")).await;
    }
    b.expect(1, "одна причина — одно").await;
    assert_eq!(b.round(0, "1"), Ok(()));
    b.say("bsc_dex: балансы: узел не ответил за 7 мс").await;
    b.expect(2, "сверка остаток прочитала, сбой — снова").await;

    // Telegram недоступен: сообщение не ушло — следующий отказ скажет снова.
    let url = b.core.inner.deps.settings.text("notify.telegram_api_url", Default::default()).unwrap();
    b.set("notify.telegram_api_url", Scope::Global, json!("http://127.0.0.1:1")).await;
    b.put(0, "0.004");
    b.refuse("0.004", "0.005", "0.0001").await;
    b.expect(2, "Telegram недоступен").await;
    b.set("notify.telegram_api_url", Scope::Global, json!(url)).await;
    b.refuse("0.004", "0.005", "0.0001").await;
    b.expect(3, "не ушедшее сказано снова").await;
}
