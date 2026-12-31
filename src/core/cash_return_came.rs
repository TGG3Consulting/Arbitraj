//! Файл: core/cash_return_came.rs
//! Что делает: решение 770, П6.4 — перевод части дошёл. По маршруту части дома нужна другая валюта (cash_return_way.rs after) — часть не «вернулась», а меняется на месте:
//! `Converting{after}` ставится одной записью с приходом, затраты перевода — завершённым шагом. Обмена после прихода нет — «вернулись», как раньше.
//! - came — одна часть одним выводом; arrived — то же правкой под замком учёта (после перезапуска);
//! - piece — кусок общего возврата группы: своя часть с новым номером, остальные куски едут прежней частью;
//! - swaps — начать обмены сделки: зовут после записи; обмен, который уже ведут, второй раз не начинается.
//!
//! Деньги к этому времени на торговом счёте: перевод туда (deposit_to_trading) — часть ожидания зачисления (transfer_credit.rs to_trading). Не переложены — обмен ждёт их.
//! Кто вызывает: cash_return_job.rs, cash_return_retry.rs, manual_cash.rs (came), cash_return_pieces.rs (piece, swaps), cash_return_state/restart/close.rs (arrived, swaps).
//! От чего зависит: cash_return_way.rs, cash_return_state (change, commit), deal_return_cost.rs, cash_swap. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::notify::human as h;

use super::cash_return_parts::{self as parts, Spot};
use super::cash_return_state::{self as st, UsdtReturn, commit};
use super::cash_return_way as way;
use super::deal::Deal;
use super::deal_cash::{self, SwapPlan};
use super::deal_return_cost::{self as cost, Relayed};
use super::engine::{Core, lk};

/// Обмен, который ждёт часть после прихода. None — не ждёт. Ошибок нет.
fn next(d: &Deal, spot: &Spot) -> Option<SwapPlan> {
    let cur = parts::part(d, spot)?.cur()?;
    way::after(d, spot, cur).cloned()
}

/// Перевод дошёл: состояние части, хронология, затраты, запись; дальше — обмен, если он нужен. Принимает: ядро, ID сделки, место части, куда ехала, сколько просили
/// вывести, итог перевода, строку хронологии. Ошибок нет.
pub(super) async fn came(core: &Core, deal: &str, (spot, to): (&Spot, &VenueId), amount: Decimal, r: &Relayed, note: &str) {
    let swapped = lk(&core.inner.deals).get(deal).is_some_and(|d| next(d, spot).is_some());
    if !swapped {
        return st::set(core, deal, r.done(amount, spot, to.clone()), note).await;
    }
    commit::commit(core, deal, |d| {
        d.note(note.to_string());
        if !arrived(d, (spot, to), amount, r) {
            parts::put(d, r.done(amount, spot, to.clone()));
        }
    })
    .await;
    swaps(core, deal);
}

/// Пришедшее — в обмен на месте. Возвращает: false — обмена после прихода у части нет, ничего не изменено. Под замком учёта. Ошибок нет.
pub(super) fn arrived(d: &mut Deal, (spot, to): (&Spot, &VenueId), amount: Decimal, r: &Relayed) -> bool {
    let Some(x) = next(d, spot) else { return false };
    super::cash_accepted::forget_finished(d, spot);
    change(d, (spot, to), (amount, spot), r, &x);
    true
}

/// Кусок общего возврата пришёл, а дома нужна другая валюта: он — своя часть и меняется сам; последний занимает место самой части. Принимает: сделку, место общей части и
/// куда она едет, сумму куска, остались ли ещё куски, итог перевода. Возвращает: false — обмена после прихода нет. Ошибок нет.
pub(super) fn piece(d: &mut Deal, (spot, to): (&Spot, &VenueId), amount: Decimal, more: bool, r: &Relayed) -> bool {
    let Some(x) = next(d, spot) else { return false };
    super::cash_accepted::forget_finished(d, spot);
    let own = if more { Spot { at: spot.at.clone(), no: Some(free(d, &spot.at)) } } else { spot.clone() };
    change(d, (&own, to), (amount, spot), r, &x);
    true
}

/// Следующий свободный номер части на площадке. Первая — без номера. Ошибок нет.
fn free(d: &Deal, at: &VenueId) -> u32 {
    let had = parts::all(d).into_iter().filter(|p| p.venue() == at).map(|p| p.spot().no.unwrap_or(1)).max();
    had.unwrap_or(1) + 1
}

/// Затраты перевода — шагом, пришедшее — обменом на `to`. Ошибок нет: затрат не посчитать (нет K) — сделка помечена.
fn change(d: &mut Deal, (own, to): (&Spot, &VenueId), (amount, from): (Decimal, &Spot), r: &Relayed, x: &SwapPlan) {
    let mut moved = r.done(amount, from, to.clone());
    moved.sign(x.give.clone());
    match cost::value(d, &moved) {
        Some(sum) => cost::step(d, own, sum, None),
        None => deal_cash::uncounted(d, format!("перевод {} {} → {}: нет K", x.give, from.at.0, to.0)),
    }
    d.note(format!("Пришло {}: дальше обмен на {} на {}", h::amount(r.credited, &x.give), x.take, h::venue(&to.0)));
    parts::put(d, UsdtReturn::change_here(r.credited, (&x.give, &x.take), own, to.clone()));
}

/// Начать обмены сделки. Ошибок нет.
pub(super) fn swaps(core: &Core, deal: &str) {
    let all: Vec<Spot> = lk(&core.inner.deals).get(deal).map(|d| parts::all(d).into_iter().filter_map(|p| p.swap()).map(|c| c.spot()).collect()).unwrap_or_default();
    for spot in all {
        super::cash_swap::start(core, deal, &spot);
    }
}
