//! Файл: tests/core_deposit_unread_562.rs
//! Что проверяет: решение 562 (Т6г и М6, проверка механизма) — ядро на временной базе (образец tests/withdraw_limit_t85.rs):
//! - (а) у биржи: пауза площадки-получателя DepositUnread (вид «только человек»), журнал core.transfer_unread;
//!   зачисление того же перевода (deposit_unread_open::on_credited — та же функция, что зовёт transfer_credit::done) —
//!   пауза снята, журнал core.control с ID сделки; повторное зачисление — ничего;
//! - «Снять паузу» человеком (risk::resume_venue) снимает и учёт: зачисление после — ничего не делает;
//! - (б): карантин монеты через claim — второй постановкой другой сделки причина не перезаписывается; при exec.top_up =
//!   да release чужой сделки карантин не снимает, своей — снимает.
//!
//! Данные: тексты ошибок — журнал бота инцидента 15.12 (решение 562); хеши и ID сделок задаёт тест (М). Моков нет.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (transfer_unread, deposit_unread_open, quarantine, transfer_watch, risk, auto_pause).

mod usdt_return_common;

use arb::core::auto_pause::Kind;
use arb::core::transfer_credit::Leg;
use arb::core::transfer_unread::{Act, apply};
use arb::core::types::{Asset, VenueId};
use arb::gateway::errors::{ErrorCode as C, GatewayError};
use arb::settings::value::Scope;
use serde_json::json;
use usdt_return_common::{dir, entries, start_with};

fn coin() -> Asset {
    Asset {
        chain: None,
        ticker: "FLOKI".into(),
        contract: Some(alloy_primitives::address!(
            "0x0000000000000000000000000000000000562a01"
        )),
    }
}

fn leg<'a>(deal: &'a str, from: &'a VenueId, to: &'a VenueId, a: &'a Asset, tx: &str) -> Leg<'a> {
    Leg {
        deal,
        from,
        to,
        asset: a,
        network: "BSC".into(),
        tx: tx.into(),
        started: chrono::Utc::now(),
    }
}

#[tokio::test]
async fn pause_lifted_by_its_transfer() {
    let d = dir("d562");
    let extra = vec![("exec.top_up", Scope::Global, json!(true))];
    let (core, j) = start_with(&d, None, extra).await;
    let (dex, phemex, a) = (VenueId("bsc_dex".into()), VenueId("phemex".into()), coin());
    let e = GatewayError::new(
        C::BadResponse,
        Some(phemex.clone()),
        "Phemex: непонятный ответ: нет поля amountEv",
    );

    // (а) у биржи: пауза DepositUnread; зачисление — снята.
    let l1 = leg("D562A", &dex, &phemex, &a, "0xA562");
    apply(&core, &l1, &e, Act::PauseVenue).await;
    let r = core.control();
    assert!(
        r.venue_paused[&phemex].contains("D562A"),
        "{:?}",
        r.venue_paused
    );
    assert_eq!(r.venue_auto[&phemex].kind, Kind::DepositUnread);
    arb::core::deposit_unread_open::on_credited(&core, &l1).await;
    assert!(!core.control().venue_paused.contains_key(&phemex));
    arb::core::deposit_unread_open::on_credited(&core, &l1).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(entries(&j, "core.transfer_unread", "D562A").await.len(), 1);
    assert_eq!(
        entries(&j, "core.control", "D562A").await.len(),
        1,
        "снятие — одна запись"
    );

    // «Снять паузу» человеком — учёт снят; зачисление после — ничего.
    let l2 = leg("D562B", &dex, &phemex, &a, "0xB562");
    apply(&core, &l2, &e, Act::PauseVenue).await;
    arb::core::risk::resume_venue(&core, &phemex);
    apply(
        &core,
        &leg("D562C", &dex, &phemex, &a, "0xC562"),
        &e,
        Act::PauseVenue,
    )
    .await;
    arb::core::deposit_unread_open::on_credited(&core, &l2).await;
    assert!(
        core.control().venue_paused.contains_key(&phemex),
        "пауза перевода C стоит"
    );

    // (б): карантин монеты — владелец один.
    let q1 = leg("D562D", &dex, &phemex, &a, "0xD562");
    apply(&core, &q1, &e, Act::Quarantine { found: false }).await;
    let first = arb::core::quarantine::reason(&core, &a).unwrap();
    assert!(first.starts_with("D562D: перевод "), "{first}");
    apply(
        &core,
        &leg("D562E", &dex, &phemex, &a, "0xE562"),
        &e,
        Act::Quarantine { found: false },
    )
    .await;
    assert_eq!(arb::core::quarantine::reason(&core, &a).unwrap(), first);
    arb::core::transfer_watch::release(&core, &a, &phemex, "D562E").await;
    assert!(
        arb::core::quarantine::reason(&core, &a).is_some(),
        "чужая сделка не снимает"
    );
    arb::core::transfer_watch::release(&core, &a, &phemex, "D562D").await;
    assert!(arb::core::quarantine::reason(&core, &a).is_none());
}
