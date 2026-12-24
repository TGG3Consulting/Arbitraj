//! Файл: tests/credit_visible_522_mcrt.rs
//! Что делает: решение 522 на живом случае MCRT 12.12 (HTX) через настоящий путь ядра (remain_fact::reconcile_as) и
//! настоящий адаптер HTX на стенде с записанными ответами баланса (tests/credit_visible_522_live):
//! 1) событие (через 3718 мс, как в журнале) — перечитали, ещё пыль (#701); опрос — депозит виден (#702): доля =
//!    запись 37875.9717, Basis::Balance;
//! 2) только пыль — предел вышел: итог тот же, что без настройки, и Warn с цифрами;
//! 3) кнопка (Unread::Button) при заданной настройке — без ожидания;
//! 4) другая сделка в пути на htx — сделка ждёт СВОЙ депозит (решение 660; ПРОВЕРКА МЕХАНИЗМА: вторая сделка задана
//!    тестом). Прежде при «неоднозначно» не ждали — основания из инцидента у этого не было, а на GTAI 24.12.2026 именно
//!    этот пропуск отдал сделкам чужие доли;
//! 5) значение на системе каталог не принимает — проверено сторожем tests/credit_visible_522_guard.rs;
//! 6) ожидание без человека — не «взял человек» за несколько пробуждений; человек тронул сделку — выход false;
//! 7) ключ события HTX (тикер без сети и контракта → venue_ticker::asset_back) совпадает с ключом сделки.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/credit_visible_522_live.

mod credit_visible_522_live;

use std::time::{Duration, Instant};

use arb::core::Core;
use arb::core::credit_alert::Unread;
use arb::core::credit_fact::Basis;
use arb::core::deal::{Deal, Step};
use arb::core::remain_fact::reconcile_as;
use arb::core::types::{Asset, BalanceChange, BalanceKind, VenueId};
use arb::settings::value::Scope;
use credit_visible_522_live::{big, d, deal, dir, logged, noted, start};
use serde_json::json;

const W: &str = "transfer.credit_visible_wait_ms";
const P: &str = "venue.status_poll_ms";

fn htx(k: &str, v: u64) -> (&str, Scope, serde_json::Value) {
    (k, Scope::Venue("htx".into()), json!(v))
}

/// Событие HTX accounts.update changeType=deposit (журнал 02:23:16.485): тикер без сети и контракта.
fn event() -> BalanceChange {
    BalanceChange {
        log_index: None,
        venue: VenueId("htx".into()),
        asset: Asset {
            chain: None,
            ticker: "MCRT".into(),
            contract: None,
        },
        delta: d("37875.9717"),
        kind: BalanceKind::Deposit,
        own: false,
        tx_hash: None,
        at: chrono::Utc::now(),
        source: "HTX accounts.update changeType=deposit".into(),
        account: None,
    }
}

/// Сверка сделки фоном. Возвращает: задачу с (итог, сделка).
fn run(core: &Core, x: Deal, mode: Unread) -> tokio::task::JoinHandle<(bool, Deal)> {
    let c = core.clone();
    tokio::spawn(async move {
        let mut x = x;
        let ok = reconcile_as(&c, &mut x, mode).await;
        (ok, x)
    })
}

#[test]
fn event_then_poll_makes_deposit_visible() {
    big(async {
        let (core, stand) = start(&dir("event"), 700, vec![htx(W, 30000), htx(P, 5000)]).await;
        let x = deal("V1");
        arb::core::ledger::save(&core, &x).await;
        let t0 = Instant::now();
        let h = run(&core, x, Unread::Stuck);
        tokio::time::sleep(Duration::from_millis(1175)).await;
        *stand.balance.lock().unwrap() = 701;
        tokio::time::sleep(Duration::from_millis(3718 - 1175)).await;
        arb::core::credit_event::on_change(&core, event()).await;
        tokio::time::sleep(Duration::from_millis(800)).await;
        let after_event = stand.hits.lock().unwrap().len();
        assert!(after_event >= 2, "событие разбудило чтение до опроса");
        *stand.balance.lock().unwrap() = 702;
        let (ok, x) = h.await.unwrap();
        assert!(ok);
        let c = x.credit.as_deref().unwrap();
        assert_eq!(
            (c.share, c.basis),
            (Some(d("37875.9717")), Some(Basis::Balance))
        );
        assert!(noted(&x, "Депозит ещё не виден"));
        assert!(noted(&x, "по опросу"));
        assert!(t0.elapsed() < Duration::from_millis(30000));
    });
}

/// Итог сверки на пыли (#701) на отдельном ядре с настройками `extra` и режимом `mode`.
async fn dust(
    name: &str,
    extra: Vec<(&str, Scope, serde_json::Value)>,
    mode: Unread,
) -> (bool, Deal, Duration) {
    let (core, _) = start(&dir(name), 701, extra).await;
    let x = deal(&format!("V2{name}"));
    arb::core::ledger::save(&core, &x).await;
    let t0 = Instant::now();
    let (ok, x) = run(&core, x, mode).await.unwrap();
    (ok, x, t0.elapsed())
}

/// Сравнимое в итоге: (итог, шаг, количество, доля, основание, остаток).
fn sum(r: &(bool, Deal, Duration)) -> String {
    let c = r.1.credit.as_deref().unwrap();
    format!("{:?}", (r.0, r.1.step, r.1.qty, c.share, c.basis, c.rest))
}

#[test]
fn limit_gives_same_result_as_without_setting() {
    big(async {
        let base = dust("base", vec![], Unread::Stuck).await;
        let (core, _) = start(&dir("limit"), 701, vec![htx(W, 2000), htx(P, 500)]).await;
        let x = deal("V2");
        arb::core::ledger::save(&core, &x).await;
        let r = run(&core, x, Unread::Stuck).await.unwrap();
        let r = (r.0, r.1, Duration::ZERO);
        assert_eq!(sum(&r), sum(&base), "предел вышел — как без настройки");
        assert!(noted(&r.1, "не стал виден"));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(logged(&core, "core.credit_fact", "пул ждущих").await);
        assert!(!noted(&base.1, "решение 522"));
    });
}

#[test]
fn button_does_not_wait() {
    big(async {
        let base = dust("nb", vec![], Unread::Button).await;
        let b = dust("button", vec![htx(W, 20000), htx(P, 500)], Unread::Button).await;
        assert_eq!(sum(&b), sum(&base));
        assert!(!noted(&b.1, "решение 522") && b.2 < Duration::from_millis(5000));
    });
}

#[test]
fn transit_other_waits_own() {
    big(async {
        let (core, stand) = start(&dir("transit"), 701, vec![htx(W, 20000), htx(P, 300)]).await;
        let mut other = deal("V3");
        other.step = Step::Transfer;
        other.at = VenueId("bsc_dex".into());
        arb::core::ledger::save(&core, &other).await;
        let x = deal("V4");
        arb::core::ledger::save(&core, &x).await;
        let h = run(&core, x, Unread::Stuck);
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(!h.is_finished(), "на счёте пыль — ждём свой депозит");
        *stand.balance.lock().unwrap() = 702;
        let (ok, x) = h.await.unwrap();
        assert!(ok && noted(&x, "Депозит виден"));
        let c = x.credit.as_deref().unwrap();
        assert_eq!((c.share, c.rest), (Some(d("37875.9717")), None));
    });
}

#[test]
fn own_wakes_are_not_human_and_human_ends_wait() {
    big(async {
        let (core, stand) = start(&dir("human"), 701, vec![htx(W, 3000), htx(P, 300)]).await;
        let x = deal("V5");
        arb::core::ledger::save(&core, &x).await;
        let (_, x) = run(&core, x, Unread::Stuck).await.unwrap();
        assert!(noted(&x, "не стал виден"));
        assert!(
            stand.hits.lock().unwrap().len() >= 4,
            "несколько пробуждений"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!logged(&core, "core.credit_fact", "сделку взял человек").await);
        let y = deal("V6");
        arb::core::ledger::save(&core, &y).await;
        let h = run(&core, y, Unread::Stuck);
        tokio::time::sleep(Duration::from_millis(700)).await;
        let mut m = core.inner.deals.lock().unwrap().get("V6").cloned().unwrap();
        m.step = Step::TakenOver;
        arb::core::ledger::save(&core, &m).await;
        let (ok, _) = h.await.unwrap();
        assert!(!ok);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(logged(&core, "core.credit_fact", "сделку взял человек").await);
    });
}

#[test]
fn event_key_matches_deal_key() {
    big(async {
        let (core, _) = start(&dir("key"), 700, vec![]).await;
        let htx = VenueId("htx".into());
        let x = deal("V7");
        let back = arb::core::venue_ticker::asset_back(&core, &htx, event().asset);
        assert_eq!(
            arb::core::coin_account::key(&htx, &back),
            arb::core::coin_account::key(&htx, x.held_asset())
        );
    });
}
