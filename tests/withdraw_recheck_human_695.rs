//! Файл: tests/withdraw_recheck_human_695.rs
//! Что делает: проверка механизма, не запись — решение 695 и действия человека: «Продано вручную» ждёт монету, отмена ожидания, «Беру на себя»
//! у другой сделки; сделка старого круга под своим ключом; частые предпроверки той же монеты сверку не будят.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common.
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::types::{ManualAction, ManualHolding};
use arb::core::{coin_ride, ledger, manual_wait};
use chrono::Utc;
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::*;
use serde_json::json;
use sha2::Digest;
use withdraw_closed_common::GOOD;

const T: &str = "695-T";

/// Карточка есть, монеты уже на Spot, монету держит другое действие, а человек ввёл сумму — ввод ждёт.
async fn typed(name: &str) -> (Desk, CoinKey) {
    let k = desk(name, BETTER).await;
    k.c.here(level(GOOD, "500000"));
    k.funding("0", LEFT);
    k.refuse(refused(REST)).await;
    k.card(REST).await;
    let key = CoinKey::of(&asset());
    assert!(coin_ride::take(k.core(), &key));
    let said = k.sold(REST, "250").await.unwrap();
    assert_eq!((k.step(REST), manual_wait::list(k.core()).len()), (Step::WaitingHuman, 1), "{said}");
    k.funding("0", "0");
    // С запасом: у владельца на счёте есть ещё столько же своих монет.
    k.spot("70000");
    (k, key)
}

/// Сумма введена и ждёт монету: ни событие, ни кнопка сделку не ведут; монета освободилась — закрывает человек, ордеров нет.
#[test]
fn a_typed_sale_that_waits_stops_the_bot() {
    alone(async {
        let (k, key) = typed("typed").await;
        k.event(SHIFT, "0").await;
        quiet().await;
        let said = k.press(REST).await.unwrap_err();
        assert!(said.contains("Ждём: ваше действие с этой монетой"), "{said}");
        assert_eq!((k.step(REST), k.sent()), (Step::WaitingHuman, (0, 0)));
        coin_ride::free_active(k.core(), &key);
        k.closed(REST).await;
        quiet().await;
        assert_eq!((k.sent(), k.deal(REST).proceeds), ((0, 0), d("250")), "{:#?}", k.lines(REST));
    });
}

/// Человек отменил ввод: сверка просыпается сама и ведёт сделку дальше.
#[test]
fn a_cancelled_sale_gives_the_deal_back_to_the_bot() {
    alone(async {
        let (k, _) = typed("cancelled").await;
        k.press(REST).await.unwrap_err();
        let id = manual_wait::list(k.core())[0].id.clone();
        command(k.core(), ManualAction::CancelManualWait { id }).await.unwrap();
        k.closed(REST).await;
        assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
    });
}

/// Монеты другой сделки у человека («Беру на себя»): они не наши, карточка так и говорит. Хватает и нам — продаётся только своё.
#[test]
fn coins_taken_over_from_another_deal_are_left_alone() {
    alone(async {
        let k = desk("taken", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        let x = other(T, "1000", Step::TakenOver);
        k.put(x.clone()).await;
        let h = ManualHolding {
            id: "h".into(),
            deal_id: T.into(),
            venue: v("bingx"),
            asset: asset(),
            qty: d("1000"),
            reason: "стенд".into(),
            taken_at: Utc::now(),
        };
        k.core().inner.holdings.lock().unwrap().insert("h".into(), (h, x));
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        let card = k.card(REST).await;
        assert!(card.contains("у других сделок 1000") && card.contains("695-T («Беру на себя»)"), "{card}");
        assert_eq!(k.sent(), (0, 0));
        k.spot("32345.47");
        k.event(SHIFT, "0").await;
        k.closed(REST).await;
        assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
        assert_eq!(*k.c.r.s.bingx.0.coin.lock().unwrap(), d("1000"));
    });
}

/// Сделка старого денежного круга: в плане — отпечаток ключа её счёта.
fn circle(key: Option<&str>) -> Deal {
    let mut x = refused(REST);
    let print = key.map(|k| hex::encode(sha2::Sha256::digest(k.as_bytes())));
    x.plan = json!({"funding_recovery": {"attempt": 1, "code": "WithdrawLocked", "signer": print}});
    x
}

/// Ключ тот же — сделка идёт дальше и продаётся; другой — счета под ним не читаются; отпечатка нет — сверить нечем. Ордеров чужим ключом нет.
#[test]
fn an_old_circle_deal_is_led_by_its_own_key_only() {
    alone(async {
        for (name, print, key, sold) in [
            ("own", Some("ключ"), "ключ", 1),
            ("foreign", Some("ключ"), "другой", 0),
            ("unknown", None, "ключ", 0),
        ] {
            let k = desk(&format!("circle-{name}"), BETTER).await;
            k.c.here(level(GOOD, "500000"));
            k.spot(LEFT);
            *k.shelf.key.lock().unwrap() = Some(key.into());
            k.refuse(circle(print)).await;
            if sold == 1 {
                k.closed(REST).await;
            } else {
                k.card(REST).await;
                assert!(k.press(REST).await.is_err());
                quiet().await;
                assert_eq!((k.step(REST), k.reads()), (Step::WaitingHuman, 0), "{name}");
            }
            assert_eq!(k.sent(), (0, sold), "{name}: {:#?}", k.lines(REST));
        }
    });
}

/// Ключ сменили между сверкой и продажей: продолжение идёт под ключом сделки, поэтому чужим ничего не продаётся.
#[test]
fn the_sale_after_the_check_keeps_the_key() {
    alone(async {
        let k = desk("circle-swap", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        k.spot(LEFT);
        *k.shelf.key.lock().unwrap() = Some("ключ".into());
        let gate = std::sync::Arc::new(recheck_695_common::vault::Gate::default());
        *k.shelf.hold_read.lock().unwrap() = Some(gate.clone());
        k.refuse(circle(Some("ключ"))).await;
        gate.inside.notified().await;
        *k.shelf.key.lock().unwrap() = Some("другой".into());
        gate.go.notify_one();
        until("сделку повели дальше", || k.alert(REST).is_none_or(|a| a.balance_recovery.is_none())).await;
        quiet().await;
        assert_eq!(k.sent(), (0, 0), "{:#?}", k.lines(REST));
        assert_ne!(k.step(REST), Step::Closed);
    });
}

/// Предпроверки той же монеты кончаются без сделки сотнями: сверка из-за них не читает счета, даже если кого-то ждёт. Покупка, которую она ждала,
/// сорвалась — читает и продолжает.
#[test]
fn prechecks_do_not_wake_the_check_but_a_failed_purchase_does() {
    alone(async {
        let k = desk("prechecks", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        let mut x = other(T, "0", Step::Buying);
        x.buy = None;
        k.put(x.clone()).await;
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        assert!(k.card(REST).await.contains("идёт покупка"));
        quiet().await;
        let (before, key) = (k.reads(), CoinKey::of(&asset()));
        for _ in 0..50 {
            assert!(coin_ride::take(k.core(), &key));
            coin_ride::release(k.core(), &key, None);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(k.reads(), before, "предпроверки читали счета");
        ledger::finish(k.core(), &mut x, Step::Closed, "составлено: покупка не исполнилась").await;
        k.closed(REST).await;
        assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
    });
}
