//! Файл: tests/credit_pair_660.rs
//! Что делает: решение 660, правки критики реализации — числа инцидента GTAI 24.12.2026 (tests/data/gtai_gate_2026-12-24),
//! ход событий — ПРОВЕРКА МЕХАНИЗМА на стенде XT (tests/live_660_common; правила пары — запись справочника XT, цена
//! покупки 0.01 — параметр теста):
//! - две сделки 4505 и 409, обе видны позже предела: поздняя монет ранней не берёт, обе возвращаются сами; пока монета
//!   занята, сторож баланса не читает и алерт не снимает;
//! - пыль закрытой соседки и прежний остаток счёта без снимка (после перезапуска) — не чужой депозит: возвращаем;
//! - справочник пар биржи ещё не загружен — повторяем позже, без отказа; загружен — сделка возвращена;
//! - на счёте лишнего на целый ордер — чужие монеты, решает человек.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/gtai_660_common, tests/live_660_common, tests/t198_common, tests/t198_live.

mod gtai_660_common;
mod live_660_common;
mod t198_common;
mod t198_live;

use std::time::Duration;

use arb::core::Core;
use arb::core::coin_key::CoinKey;
use arb::core::credit_alert::Unread;
use arb::core::credit_fact::{Basis, confirm};
use arb::core::deal::{Deal, Step};
use arb::core::remain_fact::reconcile_as;
use gtai_660_common::{deal, n};
use live_660_common::{T, V, alert, alert_of, bought, live, logged, mem, one, pair, round, share};
use rust_decimal::Decimal;
use t198_common::d;
use t198_live::{Hit, big};

const PRICE: &str = "0.01";

/// Сделка инцидента с ценой покупки.
fn own(i: usize) -> Deal {
    bought(deal(i, V, T), PRICE)
}

/// Крутит круги сверки, пока доля сделки не станет `want` (не дольше 15 с). Возвращает: стала ли.
async fn until(core: &Core, id: &str, want: Decimal) -> bool {
    for _ in 0..150 {
        if share(core, id) == Some(want) {
            return true;
        }
        round(core).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// Сверка сделки до предела ожидания: монет для неё нет — алерт человеку.
async fn goes_to_human(core: &Core, x: &Deal) {
    arb::core::ledger::save(core, x).await;
    let mut y = x.clone();
    assert!(!reconcile_as(core, &mut y, Unread::Stuck).await);
    assert_eq!(share(core, &x.id), None, "чужого не взяла");
    assert_eq!(mem(core, &x.id).step, Step::WaitingHuman);
}

#[test]
fn pair_with_late_deposits_returns_by_itself() {
    let _one = one();
    big(async {
        let old = n("/outsider");
        let (core, stand) = live("pair-660", &old.to_string(), 300).await;
        pair(&core);
        let (a, b) = (own(0), own(1));
        goes_to_human(&core, &a).await;
        // Вторая в работе — монета занята; депозит первой появился.
        let key = CoinKey::of(a.held_asset());
        assert!(arb::core::coin_ride::take(&core, &key));
        *stand.btc.lock().unwrap() = (old + a.qty).to_string();
        let id = alert_of(&core, &a.id);
        let reads = || {
            let h = stand.hits.lock().unwrap();
            h.iter().filter(|x| x.0 == Hit::Balance).count()
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        let before = reads();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(reads(), before, "монета занята — баланс не читаем");
        assert_eq!(alert_of(&core, &a.id), id, "и алерт не снимаем");
        // Предел второй вышел раньше её депозита: на счёте только монеты первой.
        goes_to_human(&core, &b).await;
        arb::core::coin_ride::free_active(&core, &key);
        assert!(until(&core, &a.id, a.qty).await, "первая вернулась");
        *stand.btc.lock().unwrap() = (old + a.qty + b.qty).to_string();
        assert!(until(&core, &b.id, b.qty).await, "вторая вернулась");
        assert_eq!(logged(&core, "core.credit_fact", "чужие монеты").await, 0);
    });
}

#[test]
fn dust_of_closed_neighbour_is_not_a_foreign_deposit() {
    let _one = one();
    big(async {
        let fact = n("/deals/1/on_account") + d("0.4");
        let (core, _) = live("dust-660", &fact.to_string(), 300).await;
        pair(&core);
        let a = own(0);
        alert(&core, &a, None).await;
        assert!(until(&core, &a.id, a.qty).await);
    });
}

#[test]
fn unloaded_pairs_are_retried_not_refused() {
    let _one = one();
    big(async {
        let fact = n("/deals/1/on_account") + d("0.4");
        let (core, _) = live("nopairs-660", &fact.to_string(), 300).await;
        let a = own(0);
        let id = alert(&core, &a, None).await;
        for _ in 0..4 {
            round(&core).await;
        }
        assert_eq!(alert_of(&core, &a.id), Some(id));
        assert_eq!(logged(&core, "core.credit_fact", "чужие монеты").await, 0);
        pair(&core);
        assert!(until(&core, &a.id, a.qty).await, "справочник загружен");
    });
}

/// Сторожа после перезапуска нет, снимка посторонних у второй сделки нет: доля — прежний остаток счёта 0.63134.
#[test]
fn short_deal_without_snapshot_returns_after_restart() {
    let _one = one();
    big(async {
        let old = n("/outsider");
        let mut b = own(1);
        let record = b.qty;
        let (core, _) = live("short-660", &(old + record).to_string(), 300).await;
        pair(&core);
        assert_eq!(b.credit.as_deref().unwrap().outsider, None);
        confirm(&mut b, old, Basis::Balance);
        alert(&core, &b, None).await;
        assert!(until(&core, &b.id, record).await);
    });
}

#[test]
fn whole_order_of_extra_coins_stays_with_human() {
    let _one = one();
    big(async {
        // 200 монет по 0.01 — 2 USDT, больше минимума ордера пары (1 USDT).
        let fact = n("/deals/1/on_account") + d("200");
        let (core, _) = live("extra-660", &fact.to_string(), 300).await;
        pair(&core);
        let a = own(0);
        let id = alert(&core, &a, None).await;
        for _ in 0..4 {
            round(&core).await;
        }
        assert_eq!(alert_of(&core, &a.id), Some(id));
        assert_eq!(logged(&core, "core.credit_fact", "чужие монеты").await, 1);
    });
}
