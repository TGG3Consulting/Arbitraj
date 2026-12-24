//! Файл: tests/core_wallet_unread_618.rs
//! Что проверяет: решение 618 (К17) — квитанция перевода на кошелёк DEX не разобрана: пауза этого кошелька, а не карантин
//! монеты (core/wallet_unread.rs), на настоящем ядре (tests/usdt_return_common; площадок в реестре нет):
//! - пауза стоит, пока не зачислены все переводы, её поставившие; снята — один раз, с журналом;
//! - «Снять паузу» человеком снимает и учёт; причины друг друга не затирают: зачисление и сверка снимают только свою;
//! - круги сверки эту паузу не снимают; перевод не сделки (кошелёк не известен) — карантин монеты, как раньше;
//! - пауза — со второго такого же ответа не раньше интервала опроса (transfer_unread.rs decide), с первого — ничего.
//!
//! Запись с хешем — tests/data/phemex_deposit_2026-12-15 (как в deposit_unread_562.rs); тексты ошибок, время и прочие
//! хеши задаёт тест (проверка механизма). Моков нет. Кто вызывает: cargo test.
//! От чего зависит: arb::core (transfer_unread, wallet_unread, deposit_unread_open, wallet_pause, reconcile_wallet).

mod usdt_return_common;

use std::time::{Duration, Instant};

use arb::core::Core;
use arb::core::deposit_unread_open::on_credited;
use arb::core::ledger::save;
use arb::core::reconcile_pause::Lift;
use arb::core::reconcile_wallet::{CheckedWallets, maybe_lift};
use arb::core::transfer_credit::Leg;
use arb::core::transfer_unread::{Act, Unread, apply, decide};
use arb::core::types::{Asset, DexAccountId, VenueId};
use arb::core::wallet_pause::{WalletPause, key};
use arb::core::wallet_unread::WHY;
use arb::gateway::contract::VenueKind;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::value::Scope;
use serde_json::json;
use usdt_return_common::{dir, doge, entries, start_with};

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn leg<'a>(deal: &'a str, from: &'a VenueId, to: &'a VenueId, a: &'a Asset) -> Leg<'a> {
    Leg {
        deal,
        from,
        to,
        asset: a,
        network: "BSC".into(),
        tx: format!("0x{deal}"),
        started: chrono::Utc::now(),
    }
}

/// Сделка с кошельком w1 в учёте. Возвращает её монету.
async fn deal(core: &Core, id: &str) -> Asset {
    let mut x = doge(id);
    x.dex_account = Some(DexAccountId("w1".into()));
    save(core, &x).await;
    x.direction.asset
}

#[tokio::test]
async fn unread_receipt_pauses_the_wallet_not_the_coin() {
    let extra = vec![("ledger.reconcile_confirm_rounds", Scope::Global, json!(1))];
    let (core, j) = start_with(&dir("w618"), None, extra).await;
    let (cex, dex) = (v("bingx"), v("bsc_dex"));
    let kinds = vec![(cex.clone(), VenueKind::Cex), (dex.clone(), VenueKind::Dex)];
    *core.inner.kinds.write().unwrap() = kinds;
    let id = key(&core, &dex, "w1");
    let e = GatewayError::new(
        ErrorCode::BadResponse,
        Some(dex.clone()),
        "квитанция не JSON",
    );
    let paused = |core: &Core| core.control().wallet_paused.get(&id).cloned();
    let quarantined = |a: &Asset| arb::core::quarantine::reason(&core, a).is_some();

    // Два перевода поставили паузу; первый зачислен — держится, второй — снята.
    let a = deal(&core, "A618").await;
    deal(&core, "B618").await;
    let (la, lb) = (leg("A618", &cex, &dex, &a), leg("B618", &cex, &dex, &a));
    apply(&core, &la, &e, Act::PauseWallet).await;
    apply(&core, &lb, &e, Act::PauseWallet).await;
    let p = paused(&core).expect("кошелёк на паузе");
    assert!(p.why.starts_with(WHY) && p.why.contains("A618"), "{p:?}");
    assert!(!quarantined(&a) && core.control().venue_paused.is_empty());
    // Чистые круги сверки её не снимают.
    let mut checked = CheckedWallets::default();
    checked
        .entry(dex.0.clone())
        .or_default()
        .insert("w1".into());
    let mut lift = Lift::default();
    for _ in 0..3 {
        maybe_lift(&core, &mut lift, &checked, &[]).await;
    }
    on_credited(&core, &la).await;
    assert!(paused(&core).is_some(), "второй перевод ещё не зачислен");
    on_credited(&core, &lb).await;
    on_credited(&core, &lb).await;
    assert!(paused(&core).is_none());
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(entries(&j, "core.control", "B618").await.len(), 1);

    // Человек снял паузу — учёт снят: зачисление позже не трогает новую чужую паузу.
    apply(&core, &la, &e, Act::PauseWallet).await;
    assert!(core.resume_wallet(&id).await);
    let other = WalletPause {
        name: "w1".into(),
        venue: dex.0.clone(),
        why: "сверка балансов: DOGE".into(),
        wallet: "w1".into(),
    };
    let put = |p: WalletPause| {
        core.inner
            .risk
            .lock()
            .unwrap()
            .wallet_paused
            .insert(id.clone(), p)
    };
    put(other.clone());
    on_credited(&core, &la).await;
    assert_eq!(paused(&core), Some(other.clone()));
    // Поверх чужой причины наша дописывается; зачисление снимает только нашу.
    apply(&core, &la, &e, Act::PauseWallet).await;
    let both = paused(&core).unwrap().why;
    assert!(both.contains(&other.why) && both.contains(WHY), "{both}");
    on_credited(&core, &la).await;
    assert_eq!(paused(&core), Some(other));
    // Чистая сверка снимает только своё: квитанция держит кошелёк, пока перевод не зачислен.
    apply(&core, &la, &e, Act::PauseWallet).await;
    let mut lift = Lift::default();
    for _ in 0..3 {
        maybe_lift(&core, &mut lift, &checked, &[]).await;
    }
    let left = paused(&core).expect("квитанция держит").why;
    assert!(left.starts_with(WHY) && !left.contains("сверка"), "{left}");
    on_credited(&core, &la).await;
    assert!(paused(&core).is_none());

    // Перевод не сделки: кошелёк не узнать — карантин монеты.
    let l = leg("возврат-618", &cex, &dex, &a);
    apply(&core, &l, &e, Act::PauseWallet).await;
    assert!(quarantined(&a));
}

/// Одна оборванная квитанция кошелёк не останавливает: нужен второй такой же ответ не раньше интервала.
#[test]
fn wallet_pause_needs_the_second_same_answer() {
    let raw = std::fs::read_to_string("tests/data/phemex_deposit_2026-12-15/depositHist_page.json")
        .unwrap();
    let line: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let page: serde_json::Value = serde_json::from_str(line["m"].as_str().unwrap()).unwrap();
    let rec = &page["data"][0];
    let tx = rec["txHash"].as_str().unwrap();
    let plain = GatewayError::new(ErrorCode::BadResponse, None, "квитанция не разобрана");
    let found = plain.clone().with_raw(rec.to_string());
    let t0 = Instant::now();
    let every = Some(Duration::from_millis(500));
    let step = |m: &mut Unread, e: &GatewayError, ms: u64| {
        decide(m, e, tx, false, t0 + Duration::from_millis(ms), every)
    };
    let mut m = Unread::default();
    assert_eq!(step(&mut m, &found, 0), Act::Nothing);
    assert_eq!(step(&mut m, &found, 100), Act::Nothing, "та же страница");
    assert_eq!(step(&mut m, &found, 600), Act::PauseWallet);
    assert_eq!(step(&mut m, &found, 9000), Act::Nothing, "одна попытка");
    // Между ними квитанция прочиталась — счёт заново.
    let mut m = Unread::default();
    step(&mut m, &found, 0);
    m.readable();
    assert_eq!(step(&mut m, &found, 600), Act::Nothing);
    // Ответ без хеша — другой вид.
    let mut m = Unread::default();
    step(&mut m, &plain, 0);
    assert_eq!(step(&mut m, &found, 600), Act::Nothing);
}
