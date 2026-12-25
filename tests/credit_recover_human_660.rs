//! Файл: tests/credit_recover_human_660.rs
//! Что делает: решение 660 — когда круг дорешения сделку НЕ берёт (числа — инцидент GTAI 24.12.2026, действия — проверка
//! механизма): K5 человек коснулся сделки между кругами; K6 на счёте монета сверх объяснённого — чужие; K11 монета
//! занята другим действием — алерт остаётся, освободилась — сделка возвращена; K15 алерт с ошибкой продажи и с
//! восстановлением баланса — дело человека.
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
use arb::core::credit_fact::pending;
use arb::core::deal::{Deal, Step};
use arb::core::types::{BalanceRecovery, CommandSource, ManualAction, ManualCommand};
use gtai_660_common::{deal, n};
use live_660_common::{T, V, alert, alert_of, live, logged, mem, one, pairs, round, share};
use rust_decimal::Decimal;
use t198_common::d;
use t198_live::big;

/// Первая сделка инцидента в «Ручном управлении» с долей 0.
async fn first_in_alert(core: &Core) -> (Deal, String) {
    let a = deal(0, V, T);
    let id = alert(core, &a, None).await;
    (a, id)
}

/// Баланс, при котором на счёте ровно запись первой и прежний остаток.
fn first_visible() -> String {
    n("/deals/1/on_account").to_string()
}

/// K5: команда человека между кругами — с этим отпечатком бот сделку не берёт.
#[test]
fn human_command_between_rounds_stops_the_bot() {
    let _one = one();
    big(async {
        let (core, _) = live("k5-660", &first_visible(), 20_000).await;
        let (a, id) = first_in_alert(&core).await;
        round(&core).await;
        // Кнопка проверки баланса здесь откажет (восстановления нет) — алерт прежний, но сделки коснулся человек.
        let action = ManualAction::CheckWithdrawalBalance {
            alert_id: id.clone(),
            auto: false,
        };
        arb::core::credit_visible_watch::human(&core, &action);
        round(&core).await;
        round(&core).await;
        assert_eq!(alert_of(&core, &a.id), Some(id.clone()));
        assert!(pending(&mem(&core, &a.id)));
        // «Беру на себя» — сделка больше не кандидат.
        let cmd = ManualCommand {
            action: ManualAction::TakeOver { alert_id: id },
            source: CommandSource::Ui,
            by: None,
            at: chrono::Utc::now(),
        };
        let _ = core.command(cmd).await;
        round(&core).await;
        round(&core).await;
        assert_eq!(mem(&core, &a.id).step, Step::TakenOver);
        assert!(!arb::core::credit_recover::ids().contains(&a.id));
    });
}

/// K6: на счёте на монету больше, чем бот может объяснить, — чужие: не возвращаем, строка одна.
#[test]
fn unexplained_coins_leave_deal_to_human() {
    let _one = one();
    big(async {
        let more = n("/deals/1/on_account") + Decimal::ONE;
        let (core, _) = live("k6-660", &more.to_string(), 20_000).await;
        // Справочник пар загружен, пары монеты в нём нет — хвост от депозита не отличить.
        pairs(&core, vec![]);
        let (a, id) = first_in_alert(&core).await;
        for _ in 0..4 {
            round(&core).await;
        }
        assert_eq!(alert_of(&core, &a.id), Some(id));
        let warn = logged(&core, "core.credit_fact", "больше записи депозита").await;
        assert_eq!(warn, 1);
    });
}

/// K11: монета занята другим действием — алерт остаётся; освободилась — сделка возвращена.
#[test]
fn busy_coin_puts_alert_back() {
    let _one = one();
    big(async {
        let (core, _) = live("k11-660", &first_visible(), 20_000).await;
        let (a, id) = first_in_alert(&core).await;
        let key = CoinKey::of(a.held_asset());
        assert!(arb::core::coin_ride::take(&core, &key));
        for _ in 0..3 {
            round(&core).await;
        }
        assert_eq!(alert_of(&core, &a.id), Some(id));
        arb::core::coin_ride::free_active(&core, &key);
        round(&core).await;
        for _ in 0..100 {
            if share(&core, &a.id).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(share(&core, &a.id), Some(d("4505")));
    });
}

/// K15: алерт с ошибкой продажи или с восстановлением баланса — дело человека.
#[test]
fn other_reasons_are_not_candidates() {
    let _one = one();
    big(async {
        let (core, _) = live("k15-660", &n("/later_balance/free").to_string(), 20_000).await;
        let a = alert(&core, &deal(0, V, T), Some("отказ биржи".into())).await;
        let b = alert(&core, &deal(1, V, T), None).await;
        if let Some((x, _)) = core.inner.alerts.lock().unwrap().get_mut(&b) {
            x.balance_recovery = Some(BalanceRecovery::default());
        }
        for _ in 0..3 {
            round(&core).await;
        }
        let m = core.inner.alerts.lock().unwrap();
        assert!(m.contains_key(&a) && m.contains_key(&b));
        assert!(arb::core::credit_recover::ids().is_empty());
    });
}
