//! Файл: core/withdraw_recovery.rs
//! Что делает: сделка после доказанного отказа вывода с BingX. Решение 695 (владелец 27.12.2026: «снова проверяет и фонд, и спот.
//! Если находит свои монеты, то продолжает свою сделку») — одно правило для кнопки, автопроверок, событий баланса и перезапуска:
//! - Spot и Funding читаются заново; количество сделки сравнивается с тем, что свободно, за вычетом монет других сделок
//!   (withdraw_recovery/proof.rs). Снимок до покупки ничего не решает и больше не делается;
//! - монеты на месте — при нужде перевод Funding → Spot и готовый «Перегон»: сделку захватывает тот, кто первый (go.rs);
//! - не нашли — карточка с числами (text.rs) и двумя кнопками; повторы, события баланса и кнопка работают дальше.
//!
//! Решение 515: позиция старого денежного круга (план circle_legacy::RECOVERY) сверяется и ведётся дальше только ключом счёта из её плана:
//! подпись BingX другим ключом блокируется до отправки (gateway/cash_signer.rs).
//! Кто вызывает: executor.rs, relay.rs и withdraw_closed_turn.rs (applies, start), commands.rs (check), credit_event.rs (wake),
//! coin_ride.rs (freed), engine.rs (resume), manual.rs (announce).
//! От чего зависит: withdraw_recovery/*, manual.rs, coin_account.rs, circle_legacy.rs, gateway/cash_signer.rs.
//! Настройки: transfer.balance_recovery_retry_ms, transfer.balance_recovery_retries_max.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use rust_decimal::Decimal;

use crate::core::types::{Asset, BalanceChange, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::coin_key::CoinKey;
use super::deal::Deal;
use super::engine::{Core, lk};
use super::op_error::OpError;

mod go;
mod money;
mod pass;
mod proof;
#[cfg(test)]
mod proof_tests;
mod text;

/// Снимка до покупки больше нет (решение 695): значений у этих типов не бывает. Сами типы и две функции ниже остаются, пока их зовёт
/// executor.rs (файл сторожа 521); убрать вместе с полем Deal.withdrawal_balance_before — docs/TASKS.md.
pub(super) type Balances = std::convert::Infallible;
pub(super) type Snapshot = std::convert::Infallible;

/// Снимок до покупки не делается. Возвращает: всегда None. Ошибок нет.
pub(super) fn start_snapshot(_: &Core, _: &VenueId, _: &Asset) -> Option<Snapshot> {
    None
}

/// Снимка нет — вызвать нельзя. Ошибок нет.
pub(super) fn take_snapshot(_: &Core, _: &Deal, snapshot: Snapshot) -> Option<Balances> {
    match snapshot {}
}

/// Кому после отказа вывода нужна сверка: вывод доказанно не ушёл, монеты куплены на BingX и ещё не перевозились. Принимает: сделку,
/// ошибку вывода. Ошибок нет.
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

/// Начинает сверку: сделка ждёт с алертом сверки, первая проверка — сразу; не нашла — карточка человеку, повторы идут дальше. Принимает:
/// ядро, сделку, отказ биржи (в журнал; в карточку он не идёт). Ошибок нет.
pub async fn start(core: &Core, deal: Deal, why: &str) {
    let (deal_id, venue) = (deal.id.clone(), deal.at.clone());
    let line = format!("{deal_id}: вывод отклонён ({why}) — читаем Spot и Funding (решение 695)");
    let deps = &core.inner.deps;
    deps.log(Level::Warn, "core.withdraw_recovery", Some(&venue.0), line, None).await;
    let reason = text::first(&deal);
    super::manual::raise_balance_recovery(core, deal, reason).await;
    let id = lk(&core.inner.alerts)
        .values()
        .find(|(alert, _)| alert.deal_id == deal_id && alert.balance_recovery.is_some())
        .map(|(alert, _)| alert.id.clone());
    let Some(id) = id else { return };
    let core = core.clone();
    tokio::spawn(async move {
        if Box::pin(check(&core, &id, false)).await.is_ok() {
            return;
        }
        announce(&core, &id).await;
        let at = At {
            venue: Some(&venue.0),
            coin: None,
        };
        let settings = &core.inner.deps.settings;
        let interval = settings.integer("transfer.balance_recovery_retry_ms", at);
        let count = settings.integer("transfer.balance_recovery_retries_max", at);
        let (Ok(interval), Ok(count)) = (interval, count) else {
            return;
        };
        for _ in 0..count {
            tokio::time::sleep(Duration::from_millis(interval)).await;
            if Box::pin(check(&core, &id, false)).await.is_ok() {
                return;
            }
        }
    });
}

/// Показывает карточку человеку (один раз). Принимает: ядро, id алерта. Ошибок нет: алерта уже нет или он показан — ничего.
pub(super) async fn announce(core: &Core, id: &str) {
    let shown = {
        let mut alerts = lk(&core.inner.alerts);
        let Some((alert, _)) = alerts.get_mut(id) else {
            return;
        };
        if !alert.balance_recovery.as_mut().is_some_and(|state| state.announce()) {
            return;
        }
        alert.clone()
    };
    // The manual record owns the Telegram message ID and can retract the card on recovery.
    super::manual::persist(core).await;
    core.inner.live.send(super::view::CoreEvent::StuckAlert(shown));
}

/// Событие баланса будит сверку и после конца повторов, и после перезапуска. Ордера — нет: продажа человека не должна сама запустить
/// продажу старых монет (решение 695). Принимает: ядро, событие. Ошибок нет.
pub(super) fn wake(core: &Core, event: &BalanceChange) {
    if event.venue.0 != "bingx" || event.own {
        return;
    }
    queue_where(core, |v, deal| {
        super::venue_ticker::ticker_on(core, deal.held_asset(), v)
            .eq_ignore_ascii_case(&event.asset.ticker)
    });
}

/// Монету отпустила другая сделка или действие: её монеты больше не мешают — сверяем снова, событие биржи об этом может не прийти
/// (решение 695). Принимает: ядро, ключ отпущенной монеты. Ошибок нет: сверок нет — ничего.
pub(super) fn freed(core: &Core, key: &CoinKey) {
    let (chain, ticker, contract) = match key {
        CoinKey::Contract(chain, address) => (chain.clone(), String::new(), Some(*address)),
        CoinKey::Ticker(chain, ticker) => (chain.clone(), ticker.clone(), None),
        CoinKey::Venue(ticker) => (None, ticker.clone(), None),
    };
    let coin = Asset { chain, ticker, contract };
    // На бирже остаток один на все сети (решение 416).
    queue_where(core, |v, deal| {
        super::coin_account::key(v, &coin) == super::coin_account::key(v, deal.held_asset())
    });
}

/// Одна проверка каждой открытой сверки: при запуске и когда открыты ключи (решение 695: до пароля владельца чтение не проходит).
/// Принимает: ядро. Ошибок нет.
pub(super) fn resume(core: &Core) {
    queue_where(core, |_, _| true);
}

/// Ставит проверку сверкам, чья площадка и сделка подходят. Ошибок нет.
fn queue_where(core: &Core, fits: impl Fn(&VenueId, &Deal) -> bool) {
    let ids = lk(&core.inner.alerts)
        .values()
        .filter(|(alert, deal)| alert.balance_recovery.is_some() && fits(&alert.venue, deal))
        .map(|(alert, _)| alert.id.clone())
        .collect::<Vec<_>>();
    for id in ids {
        queue_check(core, id);
    }
}

/// Идущие проверки: id алерта → просили ли ещё раз, пока она шла.
static WAKES: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Mutex::default);

/// Проверка отдельной задачей; просьбы за время её работы сливаются в одну. Ошибок нет.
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
            let _ = Box::pin(check(&core, &id, false)).await;
            let mut wakes = lk(&WAKES);
            if wakes.get(&id) != Some(&true) {
                wakes.remove(&id);
                break;
            }
            wakes.insert(id.clone(), false);
        }
    });
}

/// Сверка (шапка). Принимает: ядро, id алерта, нажал ли человек (ему можно повторить перевод Funding → Spot). Возвращает: текст ответа —
/// сделка ведётся дальше или сверять уже нечего. Ошибки: монеты не на месте — числа карточки; баланс не прочитан; запись не сохранена.
pub(super) async fn check(core: &Core, id: &str, hand: bool) -> Result<String, String> {
    let bound = lk(&core.inner.alerts).get(id).and_then(|(_, deal)| {
        let plan = deal.plan.get(super::circle_legacy::RECOVERY)?;
        Some(plan.get("signer").and_then(|v| v.as_str()).map(str::to_owned))
    });
    match bound {
        None => check_as(core, id, hand, None).await,
        Some(None) => Err("В плане сделки нет отпечатка ключа её счёта — сверить нечем".into()),
        Some(Some(signer)) => {
            let run = check_as(core, id, hand, Some(&signer));
            crate::gateway::cash_signer::scope(signer.clone(), run).await
        }
    }
}

/// Проверка и, если был перевод Funding → Spot, ещё одно чтение: ответ биржи доказывает только приём перевода. Второго перевода в этом же
/// заходе нет. Ошибок нет, кроме возвращаемых.
async fn check_as(core: &Core, id: &str, hand: bool, signer: Option<&str>) -> Result<String, String> {
    for hand in [hand, false] {
        if let pass::Out::End(result) = pass::pass(core, id, hand, signer).await {
            return result;
        }
    }
    Err("Перевод Funding → Spot отправлен — ждём монеты на Spot".into())
}
