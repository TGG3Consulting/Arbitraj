//! Файл: tests/credit_visible_522_watch.rs
//! Что делает: решение 522, часть «после предела» (core/credit_visible_watch.rs, credit_visible_resume.rs) на живом
//! случае MCRT 12.12 через настоящие пути ядра и адаптер HTX на стенде (tests/credit_visible_522_live): ожидание вышло
//! по пределу на пыли (#701) → доля пыль → алерт человеку (manual::raise_alert, как у бота) → стенд отдаёт #702:
//! 7) сторож снимает алерт и возвращает сделку: доля = запись 37875.9717, одно сообщение deal.credit_visible;
//! 8) человек нажал «Беру на себя» (Core::command) — сторож снят, сделка не тронута, сообщений нет;
//! 9) алерт с восстановлением баланса — не трогаем;
//! 10) на счёте 2 × запись — необъяснённых монет на целую запись (решение 660): не возвращаем, Warn;
//! 11) у копии сделки в алерте остаток «не присвоено» — решается credit_rest::for_button, запись зачисления не
//!     перезаписана.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/credit_visible_522_live.

mod credit_visible_522_live;

use std::time::Duration;

use arb::core::Core;
use arb::core::credit_alert::Unread;
use arb::core::credit_visible_watch::armed;
use arb::core::deal::{Deal, Step};
use arb::core::types::{BalanceRecovery, CommandSource, ManualAction, ManualCommand};
use arb::settings::value::Scope;
use credit_visible_522_live::{Stand, big, d, deal, dir, logged, start};
use serde_json::json;

/// Ядро после предела: сделка `id` на пыли, сторож взведён, алерт человеку. Возвращает: ядро, стенд, ID алерта.
async fn after(name: &str, id: &str) -> (Core, Stand, String) {
    let v = |k: &'static str, n: u64| (k, Scope::Venue("htx".into()), json!(n));
    let extra = vec![
        v("transfer.credit_visible_wait_ms", 1500),
        v("venue.status_poll_ms", 300),
        v("transfer.max_time_s", 30),
        // Событие выключено — dispatch пишет его в журнал одной записью вида deal.credit_visible (решение 251):
        // так тест считает сообщения, не отправляя в Telegram.
        (
            "notify.event.enabled",
            Scope::Event("deal.credit_visible".into()),
            json!(false),
        ),
    ];
    let (core, stand) = start(&dir(name), 701, extra).await;
    let mut x = deal(id);
    arb::core::ledger::save(&core, &x).await;
    arb::core::remain_fact::reconcile_as(&core, &mut x, Unread::Stuck).await;
    assert!(armed(id), "сторож взведён после предела");
    let why = "доля сделки — пыль (тест решения 522)".to_string();
    arb::core::manual::raise_alert(&core, x, None, why, None).await;
    let alert = {
        let a = core.inner.alerts.lock().unwrap();
        a.values()
            .find(|(x, _)| x.deal_id == id)
            .unwrap()
            .0
            .id
            .clone()
    };
    (core, stand, alert)
}

/// Сколько сообщений deal.credit_visible ушло (записи журнала выключенного события).
async fn sent(core: &Core) -> usize {
    tokio::time::sleep(Duration::from_millis(500)).await;
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.iter()
        .filter(|e| e.kind == "deal.credit_visible")
        .count()
}

fn mem(core: &Core, id: &str) -> Deal {
    core.inner.deals.lock().unwrap().get(id).cloned().unwrap()
}

/// Ждёт условие не дольше 10 с.
async fn until(f: impl Fn() -> bool) -> bool {
    for _ in 0..100 {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[test]
fn watch_returns_deal_when_deposit_visible() {
    big(async {
        let (core, stand, _) = after("w7", "W7").await;
        *stand.balance.lock().unwrap() = 702;
        let rec = Some(d("37875.9717"));
        assert!(until(|| mem(&core, "W7").credit.as_deref().unwrap().share == rec).await);
        assert!(logged(&core, "core.credit_fact", "сделка возвращена в работу").await);
        assert!(!armed("W7"));
        assert_eq!(sent(&core).await, 1, "одно сообщение о возврате");
    });
}

#[test]
fn human_takeover_ends_watch() {
    big(async {
        let (core, stand, alert) = after("w8", "W8").await;
        let cmd = ManualCommand {
            action: ManualAction::TakeOver { alert_id: alert },
            source: CommandSource::Ui,
            by: None,
            at: chrono::Utc::now(),
        };
        let _ = core.command(cmd).await;
        *stand.balance.lock().unwrap() = 702;
        assert!(until(|| !armed("W8")).await);
        let m = mem(&core, "W8");
        assert_eq!(m.step, Step::TakenOver);
        assert_eq!(sent(&core).await, 0, "после «Беру на себя» — ни одного");
        assert_ne!(m.credit.as_deref().unwrap().share, Some(d("37875.9717")));
    });
}

#[test]
fn balance_recovery_alert_is_left_alone() {
    big(async {
        let (core, stand, alert) = after("w9", "W9").await;
        if let Some((a, _)) = core.inner.alerts.lock().unwrap().get_mut(&alert) {
            a.balance_recovery = Some(BalanceRecovery::default());
        }
        *stand.balance.lock().unwrap() = 702;
        assert!(until(|| !armed("W9")).await);
        assert!(core.inner.alerts.lock().unwrap().contains_key(&alert));
        assert_eq!(mem(&core, "W9").step, Step::WaitingHuman);
    });
}

#[test]
fn gain_over_record_is_not_returned() {
    big(async {
        let (core, stand, alert) = after("w10", "W10").await;
        // Справочник пар биржи загружен (решение 660: до него бот не решает, хвост это или чужой депозит).
        let event = arb::gateway::events::MarketEvent::SpotPairs {
            venue: arb::core::types::VenueId("htx".into()),
            tickers: vec![],
            pairs: vec![],
            loaded_at: chrono::Utc::now(),
            cut: vec![],
        };
        core.inner.market.write().unwrap().apply(event);
        *stand.mcrt.lock().unwrap() = Some("75751.9434".into());
        *stand.balance.lock().unwrap() = 702;
        assert!(until(|| !armed("W10")).await);
        assert!(core.inner.alerts.lock().unwrap().contains_key(&alert));
        assert!(logged(&core, "core.credit_fact", "больше записи депозита").await);
    });
}

#[test]
fn rest_goes_through_for_button() {
    big(async {
        let (core, stand, alert) = after("w11", "W11").await;
        if let Some((_, dc)) = core.inner.alerts.lock().unwrap().get_mut(&alert) {
            arb::core::credit_fact::set_rest(dc, d("37875.9717"));
        }
        // Остаток — и у сделки в учёте памяти (как его оставляет credit_apply::decide), не только у копии в алерте.
        if let Some(m) = core.inner.deals.lock().unwrap().get_mut("W11") {
            arb::core::credit_fact::set_rest(m, d("37875.9717"));
        }
        *stand.balance.lock().unwrap() = 702;
        assert!(until(|| !armed("W11")).await);
        assert!(logged(&core, "core.credit_fact", "сделка возвращена в работу").await);
        let m = mem(&core, "W11");
        assert!(
            m.timeline
                .iter()
                .any(|(_, t)| t.contains("Остаток зачисления решён"))
        );
    });
}
