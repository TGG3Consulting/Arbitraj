//! Файл: tests/core_stop_notice_621.rs
//! Что проверяет: решение 621 — что остаётся после перевода, которого перестали ждать (данные — tests/stop_621_common):
//! - карантин монеты: свой снят с приходом монет, чужой (другой сделки) остаётся;
//! - пауза площадки «запись депозита не разобрана», которую держал этот перевод: снята, в журнале и в Telegram (локальный
//!   сервер вместо api.telegram.org — tests/bot_api_613_common);
//! - исход самого вывода неизвестен: бот сам ищет по хешу, кнопки прежние, монеты пришли — внесены один раз.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{stop_621_common, bot_api_613_common}.

mod bot_api_613_common;
mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod stop_621_common;
mod usdt277_common;
mod usdt_return_common;

use std::str::FromStr;
use std::time::Duration;

use alloy_primitives::B256;
use arb::core::auto_pause::{Kind, pause_venue};
use arb::core::deal::Step;
use arb::core::deposit_unread_open::register;
use arb::core::manual_own::stop_book::place;
use arb::core::quarantine;
use arb::core::types::{ChainTx, SendMethod, TxOutcome};
use arb::secrets::crypto::KdfParams;
use arb::settings::value::Scope;
use replay_587_common::Tape;
use replay_587_common::shop::Status;
use serde_json::json;
use stop_621_common::{HASH, LONG, cake, d, send, stuck, tape};
use usdt_return_common::{dir, entries};
use usdt277_common::v;
use zeroize::Zeroizing;

const LINE: &str = "сделка остановлена — продайте кнопкой";

#[tokio::test]
async fn arrival_lifts_its_own_quarantine() {
    let mut c = stuck(&dir("621own"), "n1CAKE", tape(true)).await;
    assert!(c.quarantine().unwrap().starts_with("n1CAKE: перевод "));
    c.stop().await;
    c.halt().await;
    assert!(c.quarantine().is_some(), "монеты ещё не пришли");
    c.arrive(LINE).await;
    assert!(c.quarantine().is_none());
}

#[tokio::test]
async fn arrival_keeps_the_quarantine_of_another_deal() {
    let mut c = stuck(&dir("621foreign"), "n2CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    let other = "n9CAKE: перевод CAKE на bsc_dex идёт 9 с (норма 1 с) — монета в карантине";
    quarantine::set(&c.core, &cake(), Some(other.into()));
    c.arrive(LINE).await;
    assert_eq!(c.quarantine().as_deref(), Some(other));
}

#[tokio::test]
async fn lifted_pause_is_told() {
    let mut c = stuck(&dir("621pause"), "n3CAKE", tape(true)).await;
    let (url, calls) = bot_api_613_common::bot_api().await;
    let deps = &c.core.inner.deps;
    for (name, scope, val) in [
        ("notify.telegram_api_url", Scope::Global, json!(url)),
        ("notify.telegram_chat", Scope::Global, json!("100")),
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("notify.event.enabled", Scope::Event("risk.auto_resumed".into()), json!(true)),
    ] {
        deps.settings.set(name, scope, Some(val), "тест").await.unwrap();
    }
    let word = || Zeroizing::new("пароль теста".to_string());
    let kdf = || KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
    deps.notifier.vault.create(word(), kdf()).await.unwrap();
    let token = Some(Zeroizing::new("1:t".to_string()));
    deps.notifier.vault.change(word(), arb::secrets::TELEGRAM_BOT_TOKEN, token, kdf()).await.unwrap();
    let to = v("bsc_dex");
    {
        let mut r = c.core.inner.risk.lock().unwrap();
        pause_venue(&mut r, &to, "запись депозита не разобрана".into(), Kind::DepositUnread, chrono::Utc::now());
        register(&mut r, &to, HASH, c.id);
    }
    c.stop().await;
    assert!(!c.core.inner.risk.lock().unwrap().venue_paused.contains_key(&to));
    assert_eq!(entries(&c.journal, "core.control", "ожидание прекращено человеком").await.len(), 1);
    let told = || calls.lock().unwrap().iter().filter(|(_, p)| p.to_string().contains("снова торгует")).count();
    for _ in 0..250 {
        if told() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(told(), 1, "{:?}", calls.lock().unwrap());
}

/// Ответа на вывод нет, хеш — записанного перевода.
fn lost() -> Status {
    Status::Lost(Box::new(ChainTx {
        hash: B256::from_str(HASH).unwrap(),
        nonce: 0,
        channels: vec![],
        method: SendMethod::Single,
        outcome: TxOutcome::Pending,
        block: None,
        gas_used: None,
        gas_bnb: None,
        tip_bnb: None,
        cancel_hash: None,
        cancel_gas_bnb: None,
        approve_gas_bnb: None,
        tip_hash: None,
        tip_gas_bnb: None,
    }))
}

#[tokio::test]
async fn unknown_withdrawal_is_searched_by_the_bot() {
    let cex = Tape { status: lost().into(), ..tape(true) };
    let mut c = send(&dir("621lost"), "n4CAKE", (cex, tape(false))).await;
    let e = tokio::time::timeout(LONG, &mut c.task).await.unwrap().unwrap().unwrap_err();
    assert!(e.outcome_unknown() && e.message.contains("бот сам ищет"), "{e}");
    c.halt().await;
    // Вывод не подтверждён: монеты могли и не уходить, кнопки как у обычной остановленной.
    assert_eq!((place(c.id), c.closed("sell_now"), c.rows().await.len()), (None, None, 1));
    c.arrive(LINE).await;
    let x = c.deal();
    assert_eq!((x.step, x.at.clone(), x.transit_to.clone(), x.qty), (Step::Halted, v("bsc_dex"), None, d("9.8")));
    assert_eq!((x.transfers.len(), c.asked(), c.rows().await.len()), (2, (0, 1), 0));
}
