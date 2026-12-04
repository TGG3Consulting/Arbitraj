//! Recovery after a rejected BingX withdrawal while a deposit is confirming.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, BalanceChange};
use crate::gateway::contract::{AccountRole, Venue};
use crate::gateway::errors::ErrorCode;
use crate::settings::read::At;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Balances {
    spot_free: Decimal,
    spot_total: Decimal,
    funding_free: Decimal,
    funding_total: Decimal,
}

async fn balances(gw: &dyn Venue, ticker: &Asset) -> Result<(Balances, String), String> {
    let accounts = gw
        .tradable_account_balances()
        .await
        .map_err(|e| e.message)?;
    let account = |role| {
        let account = accounts
            .iter()
            .find(|a| gw.account_role(&a.account) == role)
            .ok_or_else(|| format!("Биржа не вернула баланс счёта {role:?}"))?;
        if let Some(error) = &account.error {
            return Err(error.clone());
        }
        let (free, locked) = account
            .balances
            .iter()
            .find(|b| b.asset.eq_ignore_ascii_case(&ticker.ticker))
            .map_or((Decimal::ZERO, Decimal::ZERO), |b| (b.free, b.locked));
        Ok((free, free + locked, account.account.clone()))
    };
    let (spot_free, spot_total, _) = account(AccountRole::Trading)?;
    let (funding_free, funding_total, funding_name) = account(AccountRole::ToTrading)?;
    Ok((
        Balances {
            spot_free,
            spot_total,
            funding_free,
            funding_total,
        },
        funding_name,
    ))
}

// The Funding endpoint allows two calls/s per UID. Do not spend the whole budget
// on optional pre-buy snapshots when top-ups arrive in a burst.
static LAST_BASELINE: Mutex<Option<Instant>> = Mutex::new(None);

pub(super) async fn before_buy(core: &Core, deal: &Deal) -> Option<Balances> {
    if deal.at.0 != "bingx" {
        return None;
    }
    let asset = deal.held_asset();
    let _guard = super::credit_lock::fact_try(&deal.at, asset)?;
    let others = super::remain_others::on_account(core, deal, &deal.at);
    if !others.deals.is_empty() || !others.unclear.is_empty() || !others.leaving.is_empty() {
        return None;
    }
    let gw = super::dex_account::venue_of(core, deal, &deal.at)
        .await
        .ok()?;
    let ticker = super::venue_ticker::on_venue(core, asset, &deal.at);
    {
        let mut last = lk(&LAST_BASELINE);
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(1)) {
            return None;
        }
        *last = Some(now);
    }
    balances(gw.as_ref(), &ticker)
        .await
        .ok()
        .map(|(before, _)| before)
}

fn proven(before: &Balances, after: &Balances, qty: Decimal) -> Option<(Decimal, Decimal)> {
    let spot_gain = after.spot_total - before.spot_total;
    let fund_gain = after.funding_total - before.funding_total;
    if qty <= Decimal::ZERO
        || spot_gain < Decimal::ZERO
        || fund_gain < Decimal::ZERO
        || spot_gain + fund_gain != qty
    {
        return None;
    }
    let own_spot = spot_gain
        .min(after.spot_free - before.spot_free)
        .max(Decimal::ZERO);
    let own_fund = fund_gain
        .min(after.funding_free - before.funding_free)
        .max(Decimal::ZERO);
    Some((own_spot, own_fund))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Wait,
    Move(Decimal),
    Sell,
    ManualCard,
}

fn next(auto: bool, move_available: bool, qty: Decimal, spot: Decimal, funding: Decimal) -> Next {
    if spot >= qty {
        if auto { Next::Sell } else { Next::ManualCard }
    } else if auto && move_available && funding >= qty - spot {
        Next::Move(qty - spot)
    } else {
        Next::Wait
    }
}

pub(super) fn applies(deal: &Deal, error: &OpError) -> bool {
    deal.at.0 == "bingx"
        && (error.code == Some(ErrorCode::WithdrawLocked)
            || (error.code == Some(ErrorCode::WithdrawRejected)
                && deal.withdrawal_balance_before.is_some()))
        && error.withdraw_unsent()
        && deal.buy.is_some()
        && deal.qty > Decimal::ZERO
        && deal.transfers.is_empty()
}

pub(super) async fn start(core: &Core, deal: Deal, why: &str) {
    let deal_id = deal.id.clone();
    let venue = deal.at.clone();
    let reason =
        format!("{why}; проверяется размещение купленных монет на спотовом и фондовом счетах");
    super::manual::raise_balance_recovery(core, deal, reason).await;
    let id = lk(&core.inner.alerts)
        .values()
        .find(|(alert, _)| alert.deal_id == deal_id && alert.balance_recovery.is_some())
        .map(|(alert, _)| alert.id.clone());
    let Some(id) = id else { return };
    let core = core.clone();
    tokio::spawn(async move {
        if Box::pin(check(&core, &id, true)).await.is_ok() {
            return;
        }
        let at = At {
            venue: Some(&venue.0),
            coin: None,
        };
        let settings = &core.inner.deps.settings;
        let interval = settings.integer("transfer.balance_recovery_retry_ms", at);
        let count = settings.integer("transfer.balance_recovery_retries_max", at);
        if let (Ok(interval), Ok(count)) = (interval, count) {
            for _ in 0..count {
                tokio::time::sleep(Duration::from_millis(interval)).await;
                if Box::pin(check(&core, &id, true)).await.is_ok() {
                    return;
                }
            }
        }
        announce(
            &core,
            &id,
            "автоматические проверки баланса не подтвердили остаток",
        )
        .await;
    });
}

pub(super) async fn announce(core: &Core, id: &str, why: &str) {
    let location = lk(&core.inner.alerts)
        .get(id)
        .map(|(a, _)| (a.venue.clone(), a.asset.clone(), a.deal_id.clone()));
    let Some((venue, asset, deal_id)) = location else {
        return;
    };
    let _guard = super::credit_lock::fact(&venue, &asset).await;
    if lk(&core.inner.deals).get(&deal_id).map(|d| d.step) != Some(Step::WaitingHuman) {
        lk(&core.inner.alerts).remove(id);
        super::manual::persist(core).await;
        return;
    }
    let announced = {
        let mut alerts = lk(&core.inner.alerts);
        let Some((alert, deal)) = alerts.get_mut(id) else {
            return;
        };
        let Some(state) = alert.balance_recovery.as_mut() else {
            return;
        };
        if !state.announce() {
            return;
        }
        let initial = alert.reason.as_deref().unwrap_or_default();
        alert.reason = Some(format!("{initial}; {why}"));
        (alert.clone(), deal.clone())
    };
    let (alert, deal) = announced;
    super::manual::persist(core).await;
    core.inner.duty.alert(core, &alert, &deal);
    core.inner
        .live
        .send(super::view::CoreEvent::StuckAlert(alert.clone()));
    let text = format!(
        "{}: {}. {} {} — проверьте остаток в ручном управлении.",
        deal.id,
        alert.reason.as_deref().unwrap_or_default(),
        alert.qty,
        alert.asset.ticker
    );
    core.inner
        .deps
        .notify("stuck.loss_alert", Some(&venue.0), &text)
        .await;
}

/// A fresh balance event wakes recovery even when the bounded timer has expired or after a restart.
pub(super) fn wake(core: &Core, event: &BalanceChange) {
    if event.venue.0 != "bingx" {
        return;
    }
    let alerts = lk(&core.inner.alerts)
        .values()
        .filter(|(a, deal)| {
            a.balance_recovery.is_some()
                && super::venue_ticker::ticker_on(core, deal.held_asset(), &a.venue)
                    .eq_ignore_ascii_case(&event.asset.ticker)
        })
        .map(|(a, _)| a.id.clone())
        .collect::<Vec<_>>();
    if !alerts.is_empty() {
        let core = core.clone();
        tokio::spawn(async move {
            for id in alerts {
                let _ = Box::pin(check(&core, &id, true)).await;
            }
        });
    }
}

pub(super) async fn check(core: &Core, id: &str, auto: bool) -> Result<String, String> {
    let location = lk(&core.inner.alerts)
        .get(id)
        .filter(|(a, _)| a.balance_recovery.is_some())
        .map(|(a, _)| (a.venue.clone(), a.asset.clone()));
    let Some((venue, asset)) = location else {
        return Ok("Проверка уже завершена".into());
    };
    let guard = super::credit_lock::fact(&venue, &asset).await;
    let entry = lk(&core.inner.alerts)
        .get(id)
        .filter(|(a, _)| a.balance_recovery.is_some())
        .cloned();
    let Some((alert, mut deal)) = entry else {
        return Ok("Проверка уже завершена".into());
    };
    if !auto && !alert.visible() {
        return Err("Автоматическая сверка ещё идёт".into());
    }
    let live = lk(&core.inner.deals).get(&deal.id).map(|d| d.step);
    if live != Some(Step::WaitingHuman) {
        lk(&core.inner.alerts).remove(id);
        super::manual::persist(core).await;
        return Ok("Сделка уже сменила состояние, проверка закрыта".into());
    }
    let others = super::remain_others::on_account(core, &deal, &venue);
    if !others.deals.is_empty()
        || !others.unclear.is_empty()
        || !others.pending.is_empty()
        || !others.leaving.is_empty()
    {
        return Err("На счёте есть другие сделки или неподтверждённые движения этой монеты".into());
    }
    let gw = super::dex_account::venue_of(core, &deal, &venue).await?;
    let ticker = super::venue_ticker::on_venue(core, &asset, &venue);
    let (after, funding_account) = balances(gw.as_ref(), &ticker).await?;
    let Some((own_spot, own_fund)) = deal
        .withdrawal_balance_before
        .as_ref()
        .and_then(|before| proven(before, &after, deal.qty))
    else {
        return Err(
            "Изменение спотового и фондового балансов не подтверждает весь остаток сделки".into(),
        );
    };
    let move_available = alert
        .balance_recovery
        .is_some_and(|state| !state.funding_move_started)
        && deal.transfers.is_empty();
    match next(auto, move_available, deal.qty, own_spot, own_fund) {
        Next::Wait => Err(format!(
            "Свободно на споте {own_spot} из {} {}. Ждём подтверждения остатка",
            deal.qty, asset.ticker
        )),
        Next::Move(need) => {
            // The initial withdrawal is known unsent. Persist the move claim before making
            // it so ambiguity or restart cannot cause a second Funding transfer.
            if let Some((active, _)) = lk(&core.inner.alerts).get_mut(id) {
                if let Some(state) = active.balance_recovery.as_mut() {
                    state.funding_move_started = true;
                }
            } else {
                return Ok("Проверка уже завершена".into());
            }
            super::manual::save_alerts(core)
                .await
                .map_err(|e| format!("Не сохранена проверка баланса: {e}"))?;
            let moved =
                super::to_trading::move_from(gw.as_ref(), &funding_account, &ticker, need).await;
            let message = match moved {
                Ok(text) => format!("{text}; продажи пока нет: ждём свободный остаток на споте"),
                Err(error) => format!("{error}; перевод не повторяем, ждём фактический баланс"),
            };
            deal.note(message.clone());
            super::ledger::save(core, &deal).await;
            if let Some((active, current)) = lk(&core.inner.alerts).get_mut(id) {
                active.reason = Some(message.clone());
                *current = deal;
            }
            super::manual::persist(core).await;
            Err(message)
        }
        Next::Sell => {
            // The account lock serializes every wake and button. Commit before resuming.
            deal.step = Step::Selling;
            deal.note("Остаток после отказа вывода подтверждён на спотовом счёте");
            // On restart an interrupted sale is reconciled as such, never relaunched from this card.
            super::persist::save_deal(&core.inner.deps.db, &deal)
                .await
                .map_err(|e| format!("Не сохранён переход к продаже: {e}"))?;
            lk(&core.inner.alerts).remove(id);
            super::ledger::save(core, &deal).await;
            super::manual::persist(core).await;
            drop(guard);
            Box::pin(super::relay_here::sell_here(
                core,
                deal,
                "остаток после отказа вывода подтверждён",
            ))
            .await;
            Ok("Остаток подтверждён, запущена обычная продажа".into())
        }
        Next::ManualCard => {
            if let Some((active, _)) = lk(&core.inner.alerts).get_mut(id) {
                active.balance_recovery = None;
                active.reason = Some(
                    "Остаток подтверждён на спотовом счёте; доступно ручное управление".into(),
                );
            }
            super::manual::persist(core).await;
            Ok("Остаток подтверждён, доступна обычная карточка ручного управления".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts(spot: i64, funding: i64) -> Balances {
        Balances {
            spot_free: Decimal::from(spot),
            spot_total: Decimal::from(spot),
            funding_free: Decimal::from(funding),
            funding_total: Decimal::from(funding),
        }
    }

    #[test]
    fn attributes_only_the_proven_increase_to_the_deal() {
        let before = accounts(1, 100);
        let qty = Decimal::from(10);
        assert_eq!(proven(&before, &accounts(1, 100), qty), None);
        assert_eq!(proven(&before, &accounts(1, 111), qty), None);
        assert_eq!(
            proven(&before, &accounts(1, 110), qty),
            Some((Decimal::ZERO, qty))
        );
        assert_eq!(
            proven(&before, &accounts(11, 100), qty),
            Some((qty, Decimal::ZERO))
        );
    }

    #[test]
    fn locked_balance_is_never_eligible_for_a_move_or_sale() {
        let before = accounts(1, 100);
        let mut after = accounts(1, 100);
        after.funding_total += Decimal::TEN;
        assert_eq!(
            proven(&before, &after, Decimal::TEN),
            Some((Decimal::ZERO, Decimal::ZERO))
        );
    }

    #[test]
    fn verification_uses_spot_only_and_manual_check_never_moves_or_sells() {
        let ten = Decimal::TEN;
        let zero = Decimal::ZERO;
        assert_eq!(next(false, true, ten, zero, ten), Next::Wait);
        assert_eq!(next(false, true, ten, ten, zero), Next::ManualCard);
        assert_eq!(next(true, true, ten, ten, zero), Next::Sell);
    }

    #[test]
    fn funding_move_is_single_and_spot_receipt_is_required_after_it() {
        let zero = Decimal::ZERO;
        let ten = Decimal::TEN;
        let spot = Decimal::from(3);
        let need = Decimal::from(7);
        assert_eq!(next(true, true, ten, spot, need), Next::Move(need));
        assert_eq!(next(true, false, ten, spot, need), Next::Wait);
        assert_eq!(next(true, false, ten, spot, zero), Next::Wait);
        assert_eq!(next(true, false, ten, ten, zero), Next::Sell);
    }

    #[test]
    fn exhaust_announces_once_without_rearming_the_funding_move() {
        use crate::core::types::BalanceRecovery;
        let mut state = BalanceRecovery {
            announced: false,
            funding_move_started: true,
        };
        assert!(!state.announced);
        assert!(state.announce());
        assert!(state.announced && state.funding_move_started);
        assert!(!state.announce());
    }

    #[test]
    fn legacy_recovery_card_was_visible_and_keeps_its_move_claim() {
        use crate::core::types::BalanceRecovery;
        for (raw, expected_move) in [("false", false), ("true", true)] {
            let state: BalanceRecovery = serde_json::from_str(raw).unwrap();
            assert!(state.announced);
            assert_eq!(state.funding_move_started, expected_move);
        }
        let saved = serde_json::to_string(&BalanceRecovery::default()).unwrap();
        let restored: BalanceRecovery = serde_json::from_str(&saved).unwrap();
        assert!(!restored.announced);
        assert!(!restored.funding_move_started);
    }

}
