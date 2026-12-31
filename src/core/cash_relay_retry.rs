//! Файл: core/cash_relay_retry.rs
//! Что делает: перегон USDT, который не срывается из-за отставания узла (решение 108). Живой случай 02.11 14:16:
//! выручка NEAR (44.07 USDT) уже была в кошельке, а перевод сразу после продажи попал на сервер публичного узла BSC,
//! который ещё видел старый баланс — откат «BEP20: transfer amount exceeds balance», перегон бросили без повтора и
//! без уведомления. Теперь: (1) перед отправкой ждём, пока площадка-отправитель покажет на свободном балансе всю
//! сумму; (2) откат (SwapReverted — денег не ушло) повторяется после паузы, снова с ожиданием баланса; (3) перегон
//! так и не состоялся — уведомление usdt.relay_failed (деньги остались на площадке-отправителе).
//! Повтор — только при откате: при «исход неизвестен» и прочих ошибках вывод мог уйти, повторять нельзя.
//! Решение 236, дополнение: газ неудачных переводов из кошелька DEX — в затраты сделки возврата (deal_gas.rs).
//! Решение 587: часть с вводом человека — проверка баланса всегда, допуск и на первой попытке (manual_own/human_hold.rs).
//! Кто вызывает: core/cash_return.rs (relay).
//! От чего зависит: transfers.rs, deal_gas.rs, limits.rs (free_now), cash_return_hold.rs (резерв других, решение 405), settings.
//! Настройки: usdt_return.balance_wait_ms, usdt_return.balance_poll_ms, usdt_return.retry_attempts,
//! usdt_return.retry_pause_ms (все необязательные: не задано — без ожидания и без повтора, как раньше).

use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::{Asset, DexAccountId, Transfer, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::settings::read::At;

use super::engine::Core;
use super::cash_return_parts::Spot;
use super::cash_return_twin as twin;
use super::manual_own::human_hold;
use super::op_error::OpError;

/// Отправляет перегон с ожиданием баланса и повтором при откате. Принимает: ядро, ID, откуда, куда, счёт DEX
/// перегона (решение 132: кошелёк сделки или строки маппинга биржи; None — без DEX), монету, сумму.
/// Возвращает: (вывод, зачисление) как transfers::send. Ошибки: последняя ошибка перевода или «баланс не появился».
pub async fn send(
    core: &Core,
    id: &str,
    from: &VenueId,
    to: &VenueId,
    acc: Option<&DexAccountId>,
    asset: &Asset,
    amount: Decimal,
) -> Result<(Transfer, Transfer), OpError> {
    // Решение 236, дополнение (техлид 09.11): газ неудачных переводов из кошелька DEX (откат, отмена) каждой попытки —
    // в затраты сделки возврата (сделка уже закрыта — итог, итог дня, итог монеты: deal_gas::charge_closed).
    let mut gas = Vec::new();
    let res = Box::pin(attempts_loop(core, id, (from, to), acc, asset, amount, &mut gas)).await;
    super::cash_return_state::late::end(core, id, res.is_ok()).await;
    super::deal_gas::charge_closed(core, id, from, &mut gas).await;
    res
}

/// Попытки перегона (ожидание баланса, повтор при откате). Принимает: как send, место для газа неудачных переводов.
/// Возвращает и ошибки: как send.
async fn attempts_loop(
    core: &Core,
    id: &str,
    (from, to): (&VenueId, &VenueId),
    acc: Option<&DexAccountId>,
    asset: &Asset,
    amount: Decimal,
    gas: &mut Vec<super::deal_gas::Wasted>,
) -> Result<(Transfer, Transfer), OpError> {
    let s = &core.inner.deps.settings;
    let int = |n: &str| s.integer(n, At::default()).ok();
    let attempts = int("usdt_return.retry_attempts").unwrap_or(0) + 1;
    let pause = Duration::from_millis(int("usdt_return.retry_pause_ms").unwrap_or(0));
    // Решение 405 (ревью 3, Н3): своя сделка перегона — её резерв наш; резерв других не трогаем.
    let own = super::cash_return_hold::owner_of(core, id);
    let spot = own.as_deref().map_or_else(|| Spot::from(from), |d| super::relay_owner::spot(d, id, from));
    let mut n = 0;
    loop {
        n += 1;
        // Ревью CI t191 (переполнение стека): ожидание баланса — будущее в куче.
        // Решение 577 (P7): деньги части уже на счёте вывода по книге — баланс не ждём (чужие не засчитываются).
        let staged = own
            .as_deref()
            .map(|o| super::fund_book_core::part_ready(o, &spot, &asset.ticker, amount))
            .transpose()?
            .flatten();
        let ready = if staged.is_some() {
            Ok(amount)
        } else {
            Box::pin(wait_balance(core, (&spot, acc), (id, asset), amount, own.as_deref())).await
        };
        let budget = Box::pin(human_hold::seen(core, own.as_deref(), &spot, amount, ready)).await?;
        // Решение 770: такого же вывода другой части без номера биржи быть не должно. Место — перед самым запросом: пока часть ждёт денег, она никого не держит.
        let place = twin::place(core, own.as_deref(), &spot, (from, to), acc, asset, budget);
        if let Some(x) = &place {
            twin::enter(core, x, asset).await?;
        }
        let res = super::transfers::send_as(core, id, from, to, asset, budget, acc, gas).await;
        if let Some(x) = &place {
            twin::exit(core, x, res.as_ref().err());
        }
        match res {
            Ok(r) => return Ok(r),
            Err(e) if e.code == Some(ErrorCode::SwapReverted) && n < attempts => {
                core.inner
                    .deps
                    .log(
                        crate::storage::journal::Level::Warn,
                        "core.usdt_return",
                        Some(&from.0),
                        format!(
                            "Перегон USDT {} → {}: откат ({e}) — повтор {}/{} через {} мс",
                            from.0,
                            to.0,
                            n,
                            attempts - 1,
                            pause.as_millis()
                        ),
                        None,
                    )
                    .await;
                tokio::time::sleep(pause).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Ждёт, пока на свободном балансе площадки появится сумма (не дольше usdt_return.balance_wait_ms, опрос раз в
/// usdt_return.balance_poll_ms). Решение 405 (ревью 3, Н3): свободное — за вычетом резерва возвратов ДРУГИХ сделок
/// (cash_return_hold.rs held_except; своя — `own`); не задано ожидание — одна проверка, только если резерв других есть (иначе
/// сразу дальше, без запроса баланса — как раньше). Принимает: ядро, (место части, счёт DEX), (ID перегона, тикер), сумму,
/// свою сделку.
/// Ошибка: сумма так и не появилась (текст с балансом и резервом) — вывод не уходил (повтор по текущей логике).
async fn wait_balance(
    core: &Core,
    (spot, acc): (&Spot, Option<&DexAccountId>),
    (id, asset): (&str, &Asset),
    amount: Decimal,
    own: Option<&str>,
) -> Result<Decimal, OpError> {
    let venue = &spot.at;
    let ticker = &asset.ticker;
    let s = &core.inner.deps.settings;
    let wait = match (
        s.integer("usdt_return.balance_wait_ms", At::default()),
        s.integer("usdt_return.balance_poll_ms", At::default()),
    ) {
        (Ok(w), Ok(p)) => Some((w, p)),
        _ => None,
    };
    // Решение 770: деньги другой части той же сделки — тоже чужие.
    let reserved = |c: &Core| super::cash_return_hold::held_beside(c, venue, acc, ticker, own.map(|d| (d, spot)));
    let purse = super::cash_return::purse(core, venue, asset);
    if wait.is_none() && reserved(core).amount.is_zero() && !human_hold::at(core, own, spot) {
        return Ok(amount);
    }
    let (wait, poll) = wait.unwrap_or((0, 0));
    let debit = super::transfers::network(core, asset, venue)
        .ok()
        .and_then(|net| super::dirctx_venue::quote_network(core, venue, ticker, &net))
        .and_then(|info| {
            super::withdraw_amount::for_network(amount, Some(&info))
                .ok()
                .flatten()
        })
        .map_or(amount, |a| a.debit);
    let slack = human_hold::slack(core, own, spot, amount);
    let started = Instant::now();
    loop {
        let h = reserved(core);
        let last = match super::limits::free_now(core, venue, acc, &purse).await {
            Ok(free) if human_hold::enough(super::cash_return_hold::spendable(free, &h), debit, slack) => {
                // Retain the reservation even if terms change before the withdrawal.
                return Ok(amount.min(super::cash_return_hold::spendable(free, &h)));
            }
            // Требование Тиграна 18.11: сколько хотели перегнать, сколько на счёте, сколько и чьё в резерве, чего
            // не хватает.
            Ok(free) => format!(
                "на счёте свободно {free} {ticker}{}; для этого перегона остаётся {} — не хватает {}",
                super::cash_return_hold::suffix(&h, ticker),
                super::cash_return_hold::spendable(free, &h),
                amount - super::cash_return_hold::spendable(free, &h)
            ),
            Err(e) => e,
        };
        if started.elapsed() >= Duration::from_millis(wait) {
            return Err(OpError::from(format!(
                "перегон {id} {amount} {ticker} с {}: {last}. Вывод не отправлялся (ждали {wait} мс) — дальше повтор \
                 или «не вернулись» с кнопкой на экране «Ручное управление»",
                crate::notify::human::venue(&venue.0)
            )));
        }
        tokio::time::sleep(Duration::from_millis(poll)).await;
    }
}
