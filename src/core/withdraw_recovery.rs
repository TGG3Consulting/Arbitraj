//! Recovery after a rejected BingX withdrawal while a deposit is confirming.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::core::types::{Asset, BalanceChange, VenueId};
use crate::gateway::contract::{AccountRole, Venue};
use crate::gateway::errors::ErrorCode;
use crate::settings::read::At;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Balances {
    /// Решение 515: отпечаток ключа BingX, которым подписано чтение снимка (cash_signer); None — старые записи.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signer: Option<String>,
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
            signer: None,
            spot_free,
            spot_total,
            funding_free,
            funding_total,
        },
        funding_name,
    ))
}

// BingX Funding allows two requests/s per UID. Keep the new recovery path
// below that cap, leaving room for existing callers of the Funding endpoint.
const REST_SPACING: Duration = Duration::from_secs(1);
const MAX_SNAPSHOT_AGE: Duration = Duration::from_secs(3);
static LAST_READ: Mutex<Option<Instant>> = Mutex::new(None);
static WAKES: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Mutex::default);

fn reserve_read(now: Instant) -> Result<(), Duration> {
    let mut last = lk(&LAST_READ);
    if let Some(previous) = *last {
        let wait = REST_SPACING.saturating_sub(now.saturating_duration_since(previous));
        if !wait.is_zero() {
            return Err(wait);
        }
    }
    *last = Some(now);
    Ok(())
}

async fn recovery_read(gw: &dyn Venue, ticker: &Asset) -> Result<(Balances, String), String> {
    loop {
        match reserve_read(Instant::now()) {
            Ok(()) => return balances(gw, ticker).await,
            Err(wait) => tokio::time::sleep(wait).await,
        }
    }
}

pub(super) struct Snapshot(oneshot::Receiver<(Instant, Balances)>);

impl Snapshot {
    // Both response bodies must have been received before this nonblocking read,
    // which is made before the first buy order can start.
    fn take_at(mut self, now: Instant) -> Option<Balances> {
        let (started, before) = self.0.try_recv().ok()?;
        (now.saturating_duration_since(started) <= MAX_SNAPSHOT_AGE).then_some(before)
    }
}

pub(super) fn start_snapshot(core: &Core, venue: &VenueId, asset: &Asset) -> Option<Snapshot> {
    if venue.0 != "bingx" {
        return None;
    }
    let ticker = super::venue_ticker::on_venue(core, asset, venue);
    let venue = venue.clone();
    let core = core.clone();
    let (mut sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let Ok(gw) = core.inner.deps.gw.get(&venue).await else {
            return;
        };
        let started = Instant::now();
        if sender.is_closed() || reserve_read(started).is_err() {
            return;
        }
        // Решение 515: снимок читается под отпечатком ключа счёта; ключ не прочитан — снимка нет.
        let Ok(signer) = gw.settlement_account() else {
            return;
        };
        let read =
            crate::gateway::cash_signer::scope(signer.clone(), balances(gw.as_ref(), &ticker));
        tokio::select! {
            _ = sender.closed() => {}
            read = read => {
                if let Ok((mut before, _)) = read {
                    before.signer = Some(signer);
                    let _ = sender.send((started, before));
                }
            }
        }
    });
    Some(Snapshot(receiver))
}

/// Снимок для тестов на записанных цифрах (живая GLMR 09.12.2026): Spot свободно/всего, Funding свободно/всего.
#[cfg(test)]
pub(super) fn test_balances(v: [Decimal; 4], signer: Option<&str>) -> Balances {
    Balances {
        signer: signer.map(str::to_owned),
        spot_free: v[0],
        spot_total: v[1],
        funding_free: v[2],
        funding_total: v[3],
    }
}

/// Решение 515: доказанный прирост (spot, funding) сделки — для тестов GLMR.
#[cfg(test)]
pub(super) fn test_proven(b: &Balances, a: &Balances, qty: Decimal) -> Option<(Decimal, Decimal)> {
    proven(b, a, qty)
}

pub(super) fn take_snapshot(core: &Core, deal: &Deal, snapshot: Snapshot) -> Option<Balances> {
    let before = snapshot.take_at(Instant::now())?;
    let _guard = super::credit_lock::fact_try(&deal.at, deal.held_asset())?;
    isolated(core, deal).then_some(before)
}

fn isolated(core: &Core, deal: &Deal) -> bool {
    let others = super::remain_others::on_account(core, deal, &deal.at);
    others.deals.is_empty()
        && others.unclear.is_empty()
        && others.pending.is_empty()
        && others.leaving.is_empty()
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
        && matches!(
            error.code,
            Some(ErrorCode::WithdrawLocked | ErrorCode::WithdrawRejected)
        )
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
        let mut last_error = match Box::pin(check(&core, &id, true)).await {
            Ok(_) => return,
            Err(error) => error,
        };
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
                match Box::pin(check(&core, &id, true)).await {
                    Ok(_) => return,
                    Err(error) => last_error = error,
                }
            }
        }
        let why = format!("автоматические проверки баланса не подтвердили остаток: {last_error}");
        announce(&core, &id, &why).await;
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
    let waiting = lk(&core.inner.deals).get(&deal_id).map(|d| d.step) == Some(Step::WaitingHuman);
    let announced = {
        let mut alerts = lk(&core.inner.alerts);
        let Some((alert, _)) = alerts.get_mut(id) else {
            return;
        };
        if alert.deal_id != deal_id || alert.venue != venue || alert.asset != asset {
            return;
        }
        let Some(state) = alert.balance_recovery.as_mut() else {
            return;
        };
        if !waiting {
            alerts.remove(id);
            None
        } else {
            if !state.announce() {
                return;
            }
            let initial = alert.reason.as_deref().unwrap_or_default();
            alert.reason = Some(format!("{initial}; {why}"));
            Some(alert.clone())
        }
    };
    // The manual record owns the Telegram message ID and can retract the card on recovery.
    super::manual::persist(core).await;
    if let Some(alert) = announced {
        core.inner
            .live
            .send(super::view::CoreEvent::StuckAlert(alert));
    }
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
    for id in alerts {
        queue_check(core, id);
    }
}

/// Recheck durable recovery entries once after startup, including a Funding
/// move whose Spot event arrived while the process was stopped.
pub(super) fn resume(core: &Core) {
    let ids = lk(&core.inner.alerts)
        .values()
        .filter(|(alert, _)| alert.balance_recovery.is_some())
        .map(|(alert, _)| alert.id.clone())
        .collect::<Vec<_>>();
    for id in ids {
        queue_check(core, id);
    }
}

fn queue_check(core: &Core, id: String) {
    use std::collections::hash_map::Entry;
    match lk(&WAKES).entry(id.clone()) {
        Entry::Occupied(mut entry) => {
            entry.insert(true);
            return;
        }
        Entry::Vacant(entry) => {
            entry.insert(false);
        }
    }
    let core = core.clone();
    tokio::spawn(async move {
        loop {
            let _ = Box::pin(check(&core, &id, true)).await;
            let mut wakes = lk(&WAKES);
            if wakes.get(&id) != Some(&true) {
                wakes.remove(&id);
                break;
            }
            wakes.insert(id.clone(), false);
        }
    });
}

/// Решение 515: позиция из денежного круга (план circle_legacy::RECOVERY) сверяется, переводит Funding → Spot и
/// продаёт только ключом счёта круга, которым прочитан снимок до покупки: отпечатки не совпали или нет — без движения;
/// совпали — всё под cash_signer::scope (подпись BingX другим ключом блокируется до отправки, venues/bingx/rest.rs).
pub(super) async fn check(core: &Core, id: &str, auto: bool) -> Result<String, String> {
    let bound = lk(&core.inner.alerts).get(id).and_then(|(_, deal)| {
        let plan = deal.plan.get(super::circle_legacy::RECOVERY)?;
        let expected = plan
            .get("signer")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let seen = deal
            .withdrawal_balance_before
            .as_ref()
            .and_then(|b| b.signer.clone());
        Some(expected.filter(|e| Some(e) == seen.as_ref()))
    });
    match bound {
        None => check_bound(core, id, auto).await,
        Some(None) => {
            Err("Счёт круга и снимок Spot/Funding до покупки не подтверждены одним ключом".into())
        }
        Some(Some(signer)) => {
            crate::gateway::cash_signer::scope(signer, check_bound(core, id, auto)).await
        }
    }
}

async fn check_bound(core: &Core, id: &str, auto: bool) -> Result<String, String> {
    let mut moved = false;
    let result = check_once(core, id, auto, &mut moved).await;
    if moved {
        // The acknowledgement only proves the move was accepted. Re-read
        // Spot once even if the event is lost or the REST retry count is unset.
        return check_once(core, id, auto, &mut moved).await;
    }
    result
}

async fn check_once(
    core: &Core,
    id: &str,
    auto: bool,
    moved_to_spot: &mut bool,
) -> Result<String, String> {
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
    if !isolated(core, &deal) {
        return Err("На счёте есть другие сделки или неподтверждённые движения этой монеты".into());
    }
    let Some(before) = deal.withdrawal_balance_before.as_ref() else {
        return Err("Нет подтверждённого снимка Spot и Funding до отправки покупки".into());
    };
    let gw = super::dex_account::venue_of(core, &deal, &venue).await?;
    let ticker = super::venue_ticker::on_venue(core, &asset, &venue);
    let (after, funding_account) = recovery_read(gw.as_ref(), &ticker).await?;
    let Some((own_spot, own_fund)) = proven(before, &after, deal.qty) else {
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
            *moved_to_spot = moved.is_ok();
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

    fn cat_snapshot(spot: &str, funding: &str) -> Balances {
        use crate::venues::bingx::all_balances_parse::{funding_balances, spot_balances};

        let venue = VenueId("bingx".into());
        let spot_json = serde_json::from_str(spot).unwrap();
        let fund_json = serde_json::from_str(funding).unwrap();
        let spot = spot_balances(&venue, &spot_json).unwrap();
        let fund = funding_balances(&venue, &fund_json).unwrap();
        let cat = |rows: Vec<crate::core::types::Balance>| {
            rows.into_iter()
                .find(|row| row.asset == "CAT")
                .map_or((Decimal::ZERO, Decimal::ZERO), |row| {
                    (row.free, row.free + row.locked)
                })
        };
        let (spot_free, spot_total) = cat(spot);
        let (funding_free, funding_total) = cat(fund);
        Balances {
            signer: None,
            spot_free,
            spot_total,
            funding_free,
            funding_total,
        }
    }

    fn recorded_now() -> Balances {
        cat_snapshot(
            include_str!("../../tests/data/bingx/cat_spot_live_2026-12-04.json"),
            include_str!("../../tests/data/bingx/cat_funding_empty_live.json"),
        )
    }

    fn recorded_history() -> Balances {
        cat_snapshot(
            include_str!("../../tests/data/bingx/cat_spot_at_funding_capture.json"),
            include_str!("../../tests/data/bingx/cat_funding_data_2026-12-04.json"),
        )
    }

    #[test]
    fn recorded_cat_refusal_balances_cannot_authorize_a_funding_move_or_sale() {
        let before = recorded_history();
        let after = recorded_now();
        // Even treating either post-incident capture as a baseline would not
        // prove the actual trade quantity. No historical pre-buy body exists.
        let filled = "10303207.648820000004".parse().unwrap();
        assert_eq!(proven(&before, &after, filled), None);
        assert_eq!(proven(&after, &before, filled), None);
    }

    #[test]
    fn buy_never_waits_for_pending_or_stale_snapshot() {
        let now = Instant::now();
        let (sender, receiver) = oneshot::channel();
        assert!(Snapshot(receiver).take_at(now).is_none());
        assert!(sender.send((now, recorded_now())).is_err());

        let (sender, receiver) = oneshot::channel();
        sender.send((now, recorded_now())).unwrap();
        assert!(Snapshot(receiver).take_at(now + MAX_SNAPSHOT_AGE).is_some());

        let (sender, receiver) = oneshot::channel();
        sender.send((now, recorded_now())).unwrap();
        assert!(
            Snapshot(receiver)
                .take_at(now + MAX_SNAPSHOT_AGE + Duration::from_millis(1))
                .is_none()
        );
    }

    #[test]
    fn attributes_only_the_proven_increase_to_the_deal() {
        let before = recorded_history();
        let qty = before.funding_free;
        let mut still_available = before.clone();
        assert_eq!(proven(&before, &still_available, qty), None);
        still_available.funding_total += qty;
        still_available.funding_free += qty;
        assert_eq!(
            proven(&before, &still_available, qty),
            Some((Decimal::ZERO, qty))
        );
        assert_eq!(proven(&before, &still_available, qty + Decimal::ONE), None);
    }

    #[test]
    fn locked_balance_is_never_eligible_for_a_move_or_sale() {
        let before = recorded_history();
        let mut after = before.clone();
        after.funding_total += before.funding_free;
        assert_eq!(
            proven(&before, &after, before.funding_free),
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
