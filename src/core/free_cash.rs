//! Файл: core/free_cash.rs
//! Что делает: решение 770, П5.1 — память свободных денег биржи со списком валют: по каждой валюте последний прочитанный остаток. Запросов
//! сама не делает и таймеров не имеет: пишут её чтение баланса перед покупкой (limits.rs free_now) и снимок панели (balances_cache.rs).
//! - short: у пары нет денег в её валюте — «свободно минус резерв возвратов», то же число, что у предпроверки (limits.rs buy_free), меньше
//!   наименьшего ордера пары, или биржа только что отказала «не хватает средств». Такая пара идёт после пары с деньгами (evaluate_order.rs).
//!   Остаток ещё не читали — деньги считаются: иначе пару никто не проверит;
//! - push: отказ впервые показал, что денег нет, а у монеты на тех же площадках есть пара с деньгами — новый пересчёт монеты сразу. Отказ,
//!   который ничего нового не показал, пересчёта не ставит — по кругу не ходит;
//! - zero: предпроверка прочитала «свободно 0» — паузу «ждёт пополнения» ставит route_funds_hold.rs;
//! - остаток вырос между двумя чтениями — пауза этой валюты снимается, как событием поступления (route_funds.rs release_cash).
//!
//! Списка валют у биржи нет — памяти нет, всё как раньше. Замок свой, берётся последним: под ним ничего не читается и не ждётся.
//! Кто вызывает: limits.rs, balances_cache.rs (note), route_funds_hold.rs (refused, zero), credit_event.rs, ledger.rs (forget),
//! evaluate_order.rs (short), executor.rs (short, reads, push).
//! От чего зависит: cash_return_hold.rs, dirctx_venue.rs (правила пары), route_funds.rs, tick_sched.rs, settings/venue_quotes.rs.
//! Настройки: venue.quote_list, venue.quote_asset (только чтение).

use std::collections::HashMap;
use std::sync::Mutex;

use rust_decimal::Decimal;

use crate::core::types::{Direction, VenueId};
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::engine::{Core, lk, rd};

/// Одна валюта биржи.
#[derive(Debug, Clone, Default)]
struct Seen {
    /// Свободно по последнему чтению. None — не читали или было поступление.
    free: Option<Decimal>,
    /// После этого чтения биржа отказала «не хватает средств».
    refused: bool,
    /// Сколько раз читали.
    reads: u64,
}

/// Память бота: (биржа, тикер валюты).
#[derive(Debug, Default)]
pub struct Memory(Mutex<HashMap<(VenueId, String), Seen>>);

/// Задан ли у биржи список валют. Первое сравнение — в памяти: у бота без списков дальше него не идёт. Ошибок нет.
pub(super) fn listed(core: &Core, v: &VenueId) -> bool {
    core.inner.cash_rates.any() && venue_quotes::is_set(&core.inner.deps.settings, &v.0)
}

/// Ключ валюты покупки направления. None — списка у биржи нет. Ошибок нет.
fn key(core: &Core, d: &Direction) -> Option<(VenueId, String)> {
    if !listed(core, &d.buy_on) {
        return None;
    }
    let at = At { venue: Some(&d.buy_on.0), coin: None };
    let cur = venue_quotes::name(&core.inner.deps.settings, at, &d.buy_cash).ok()?;
    Some((d.buy_on.clone(), cur))
}

fn get(core: &Core, d: &Direction) -> Option<((VenueId, String), Seen)> {
    let key = key(core, d)?;
    let seen = lk(&core.inner.free_cash.0).get(&key).cloned()?;
    Some((key, seen))
}

/// Прочитан остаток. Вырос — пауза «ждёт пополнения» этой валюты снята. Принимает: ядро, биржу, тикер, свободно. Ошибок нет.
pub(super) fn note(core: &Core, v: &VenueId, ticker: &str, free: Decimal) {
    if !listed(core, v) {
        return;
    }
    let s = &core.inner.deps.settings;
    let at = At { venue: Some(&v.0), coin: None };
    if !venue_quotes::list(s, at).is_ok_and(|all| all.iter().any(|t| t == ticker)) {
        return;
    }
    let grew = {
        let mut all = lk(&core.inner.free_cash.0);
        let x = all.entry((v.clone(), ticker.to_string())).or_default();
        // Прежнее чтение неизвестно, а биржа отказала: любой остаток — новость.
        let was = x.free.or(x.refused.then_some(Decimal::ZERO));
        let grew = was.is_some_and(|w| free > w);
        *x = Seen { free: Some(free), refused: x.refused && !grew, reads: x.reads + 1 };
        grew
    };
    if grew && let Ok(main) = venue_quotes::base(s, at) {
        super::route_funds::release_cash(v, &venue_quotes::label(&main, ticker));
    }
}

/// Биржа отказала покупке «не хватает средств». Ошибок нет.
pub(super) fn refused(core: &Core, d: &Direction) {
    if let Some(key) = key(core, d) {
        lk(&core.inner.free_cash.0).entry(key).or_default().refused = true;
    }
}

/// Поступление или закрытая сделка: прежний остаток больше не верен. Принимает: ядро, биржу, тикер. Ошибок нет.
pub(super) fn forget(core: &Core, v: &VenueId, ticker: &str) {
    if listed(core, v)
        && let Some(x) = lk(&core.inner.free_cash.0).get_mut(&(v.clone(), ticker.to_string()))
    {
        (x.free, x.refused) = (None, false);
    }
}

/// То же для валюты покупки направления. Ошибок нет.
pub(super) fn forget_buy(core: &Core, d: &Direction) {
    if let Some((v, cur)) = key(core, d) {
        forget(core, &v, &cur);
    }
}

/// Сколько раз читали остаток валюты покупки. Ошибок нет.
pub fn reads(core: &Core, d: &Direction) -> u64 {
    get(core, d).map_or(0, |(_, x)| x.reads)
}

/// Остаток прочитан после отметки `reads`, и свободно 0. Ошибок нет.
pub(super) fn zero(core: &Core, d: &Direction, reads: u64) -> bool {
    get(core, d).is_some_and(|(_, x)| x.reads > reads && x.free.is_some_and(|f| f <= Decimal::ZERO))
}

/// Нет денег на покупку в валюте пары. Не известно или списка у биржи нет — false. Только память. Ошибок нет.
pub fn short(core: &Core, d: &Direction) -> bool {
    let Some(((venue, cur), seen)) = get(core, d) else { return false };
    if seen.refused {
        return true;
    }
    let Some(free) = seen.free else { return false };
    let left = super::cash_return_hold::spendable(free, &super::cash_return_hold::held(core, &venue, None, &cur));
    left <= Decimal::ZERO || left < least(core, d)
}

/// Наименьший ордер покупки пары в её валюте: по сумме и по количеству × цена прошлого прохода. Правил нет в памяти — 0. Ошибок нет.
fn least(core: &Core, d: &Direction) -> Decimal {
    let ticker = super::venue_ticker::ticker_on(core, &d.asset, &d.buy_on);
    let Ok(Some(p)) = super::dirctx_venue::pair_rules(core, &d.buy_on, &ticker, &d.buy_cash) else {
        return Decimal::ZERO;
    };
    let price = rd(&core.inner.spreads).get(d).and_then(|v| v.prices.as_ref()).map(|x| x.own.map_or(x.buy, |own| own.0));
    let by_qty = p.min_qty.unwrap_or_default() * price.unwrap_or_default();
    p.min_notional.unwrap_or_default().max(by_qty)
}

/// Сделки нет: если отказ впервые показал, что денег в валюте пары нет, а у монеты на тех же площадках есть пара с деньгами, — пересчёт монеты
/// сразу. Звать, когда монета свободна. Принимает: ядро, направление, было ли «денег нет» до попытки. Ошибок нет.
pub(super) fn push(core: &Core, d: &Direction, before: bool) {
    if before || !short(core, d) {
        return;
    }
    let all = {
        let coins = rd(&core.inner.coins);
        super::ticker_index::find(core, &coins, &d.asset).map(|c| c.directions()).unwrap_or_default()
    };
    let other = |x: &Direction| x.buy_on == d.buy_on && x.sell_on == d.sell_on && x.buy_cash != d.buy_cash;
    if all.iter().any(|x| other(x) && !short(core, x)) {
        super::tick_sched::schedule_set(core, d.asset.clone(), [d.buy_on.clone()].into());
    }
}
