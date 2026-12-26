//! Файл: core/withdraw_closed_wait.rs
//! Что делает: решение 685 — само ожидание открытия вывода (решает withdraw_closed.rs plan). Сделка стоит застрявшей на бирже, вывод не
//! запрошен. На каждый тик монеты — котировка продажи здесь: итог сделки ≥ 0 (у остатка — и не ниже его себестоимости) — продажа сразу,
//! с проверкой под ходом очереди (sell_here_ok.rs). Ордер не исполнился — обычные повторы, затем снова сюда до того же срока. Срок вышел
//! или человек просит решить самому (withdraw_closed_ask.rs) — ожидание кончается: «Перегон» с начала или обычный алерт с кнопками.
//! Запись учёта перечитывается на каждом тике: чужая правка (поздний газ, количество) не теряется. Шаг или площадка другие — сделку
//! ведёт кто-то ещё, ожидание уходит без ордера и без записи.
//!
//! Кто вызывает: withdraw_closed_turn.rs (begin, human). От чего зависит: stuck_lag.rs (Ticks), stuck_quote.rs, sell_turn_fresh.rs, sell_here_ok.rs, sell_rest.rs,
//! withdraw_closed.rs, withdraw_closed_{ask,seat}.rs, return_again.rs (job), return_ours.rs (on_hand), manual.rs, ledger.rs. Настройки: нет;
//! уведомление — событие stuck.detected.

use chrono::{DateTime, Utc};
use tokio::time::Instant;

use crate::core::types::VenueId;
use crate::notify::human::{self as h, Msg};
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::sell_here_ok::{HereOk, PROFIT_HERE, try_sell_if};
use super::sell_loop::Job;
use super::stuck_lag::Ticks;
use super::stuck_quote as q;
use super::withdraw_closed::{left, parked};
use super::withdraw_closed_ask as ask;
use super::withdraw_closed_seat::Seat;

/// Что делает: начинает ожидание — продолжением цикла продажи. Конец у сделки уже стоит — ждём до него. Принимает: ядро, сделку, место и
/// конец, цель, ради которой ждём, продавать ли здесь при итоге ≥ 0. Ошибок нет.
#[inline(never)]
pub fn begin(core: &Core, mut deal: Deal, (seat, end): (Seat, DateTime<Utc>), to: &VenueId, profit_first: bool) -> Job {
    let (core, to) = (core.clone(), to.clone());
    parked(&mut deal);
    let mark = deal.withdraw_closed.get_or_insert_with(Default::default);
    let first = mark.until.is_none();
    let end = *mark.until.get_or_insert(end);
    let at = end.format("%H:%M:%S");
    deal.note(format!("Вывод с {} закрыт биржей: ждём до {at} UTC, затем снова выбираем выход (лучше — {}, решение 685)", deal.at.0, to.0));
    Box::pin(async move {
        // Подписка — до первого ожидания: тик, пришедший за время записи, не теряется.
        let ticks = Ticks::new(&core);
        super::ledger::save(&core, &deal).await;
        if first {
            told(&core, &deal, &to, end).await;
        }
        let id = deal.id.clone();
        hold(&core, deal, ticks, end, profit_first).await;
        ask::quiet(&core, &id);
        drop(seat);
    })
}

/// Журнал и уведомление о начале ожидания, с кнопкой «Решу сам». Ошибок нет.
async fn told(core: &Core, deal: &Deal, to: &VenueId, end: DateTime<Utc>) {
    let (deps, at) = (&core.inner.deps, end.format("%H:%M:%S").to_string());
    let text = format!("{}: вывод с {} закрыт биржей, ждём до {at} UTC ради {}", deal.id, deal.at.0, to.0);
    deps.log(Level::Warn, "core.withdraw_closed", Some(&deal.at.0), text, None).await;
    let text = Msg::new(h::WARN, "Монета ждёт открытия вывода")
        .card(super::deal_card::card(deal))
        .kv("Вывод закрыт", format!("{} — слишком частые запросы, монета ни при чём", h::venue(&deal.at.0)))
        .kv("Ждём до", format!("{at} UTC"))
        .kv("Что бот делает", format!("станет выгодно здесь — продаст сразу; потом снова сравнит, сейчас лучше {}", h::venue(&to.0)))
        .id(&deal.id)
        .render();
    let acts = vec![crate::notify::acts::e::stop_wait(&deal.id)];
    deps.notify_acts("stuck.detected", Some(&deal.at.0), &text, acts).await;
}

/// Запись учёта вместо копии задачи (шапка); отметки, которых в учёте нет, — от задачи. None — сделку ведёт кто-то ещё. Ошибок нет.
fn record(core: &Core, deal: &Deal) -> Option<Deal> {
    let deals = lk(&core.inner.deals);
    let now = deals.get(&deal.id).filter(|d| d.step == Step::Stuck && d.at == deal.at)?.clone();
    let (reselected, recounted, fact_unread) = (deal.reselected, deal.recounted, deal.fact_unread);
    Some(Deal { reselected, recounted, fact_unread, withdraw_closed: deal.withdraw_closed.clone(), ..now })
}

/// Как record, со строкой журнала об изменившемся количестве или чужом хозяине. Ошибок нет.
async fn fresh(core: &Core, deal: &Deal) -> Option<Deal> {
    let now = record(core, deal);
    if now.as_ref().is_some_and(|d| d.qty == deal.qty) {
        return now;
    }
    let text = match &now {
        Some(d) => format!("{}: пока ждали открытия вывода, количество изменилось: {} → {}, ждём дальше", deal.id, deal.qty, d.qty),
        None => format!("{}: ожидание открытия вывода кончено — сделку ведёт другой", deal.id),
    };
    core.inner.deps.log(Level::Warn, "core.withdraw_closed", Some(&deal.at.0), text, None).await;
    now
}

/// Ожидание (шапка). Принимает: ядро, сделку, подписку на тики, конец, продавать ли здесь при итоге ≥ 0. Ошибок нет.
async fn hold(core: &Core, mut deal: Deal, mut ticks: Ticks, end: DateTime<Utc>, profit_first: bool) {
    let stop = Instant::now() + (end - Utc::now()).to_std().unwrap_or_default();
    let bell = ask::bell(core, &deal.id);
    let mut first = true;
    while Instant::now() < stop && !ask::asked(core, &deal.id) {
        let tick = tokio::select! {
            _ = bell.notified() => continue,
            tick = ticks.next(core, &deal, Some(stop)) => tick,
        };
        if !tick {
            tokio::time::sleep_until(stop).await;
            break;
        }
        let Some(now) = fresh(core, &deal).await else { return };
        deal = now;
        if profit_first {
            let Some(kept) = here(core, deal, &mut first).await else { return };
            deal = kept;
        }
    }
    let Some(now) = fresh(core, &deal).await else { return };
    if let Some(who) = ask::take(core, &deal.id) {
        return human(core, now, &who).await;
    }
    // Срок считан по часам, блокировка у адаптера — по монотонному времени: разошлись на миг — дождаться и его.
    if let Some(c) = left(core, &deal.at).filter(|c| c.left <= c.gap) {
        tokio::time::sleep(c.left).await;
    }
    let ended = lk(&core.inner.deals).get_mut(&deal.id).filter(|d| d.step == Step::Stuck && d.at == deal.at).map(|d| {
        d.note("Ожидание открытия вывода кончилось — снова выбираем выход (решение 685)");
    });
    let Some(deal) = ended.and_then(|()| record(core, &now)) else { return };
    super::ledger::save_now(core, &deal.id).await;
    let why = "после ожидания открытия вывода";
    if let Some(deal) = super::return_ours::on_hand(core, deal, why).await {
        super::sell_loop::hop(super::return_again::job(core, deal, profit_first)).await;
    }
}

/// Продажа здесь, если стало выгодно (шапка). Котировки нет — ждём дальше, первый раз — строка журнала; не задана настройка — сделка
/// остановлена, как в «Ожидании» (stuck.rs wait). Принимает: `first` — котировка ещё не отказывала. Возвращает: сделку — ждать дальше; None — ордер ушёл или сделки у задачи нет. Ошибок нет.
async fn here(core: &Core, deal: Deal, first: &mut bool) -> Option<Deal> {
    let raw = Box::pin(super::sell_turn_fresh::once(core, &deal)).await;
    let v = match Box::pin(super::sell_turn_fresh::settled(core, &deal, raw)).await {
        Ok((v, _, _)) => v,
        Err(e) if q::not_configured(&e) => {
            q::halt_not_configured(core, deal, &e).await;
            return None;
        }
        Err(e) => {
            q::no_quote_once(core, &deal, &e, first).await;
            return Some(deal);
        }
    };
    let good = super::sell::profitable(&deal, v) && super::sell_rest::ok(core, &deal, deal.qty, v);
    if !good || ask::asked(core, &deal.id) {
        return Some(deal);
    }
    let deal = fresh(core, &deal).await?;
    let why = "пока ждали открытия вывода, продажа здесь стала выгодной (решение 685)";
    match Box::pin(try_sell_if(core, deal, why, PROFIT_HERE)).await {
        HereOk::NotNow(d, _) => Some(*d),
        HereOk::Sold | HereOk::Gone => None,
    }
}

/// Что делает: человек решает сам — обычный алерт с готовыми кнопками. Принимает: ядро, сделку (ордера в полёте нет), кто просил. Ошибок нет.
pub async fn human(core: &Core, deal: Deal, who: &str) {
    let raw = Box::pin(super::sell_turn_fresh::once(core, &deal)).await;
    let value = Box::pin(super::sell_turn_fresh::settled(core, &deal, raw)).await;
    let why = format!(
        "ждали открытия вывода с {}, решить попросил человек ({who}). Пока вывод закрыт, «Продать и перегнать» продаст здесь без порога убытка",
        h::venue(&deal.at.0)
    );
    super::manual::raise_quoted(core, deal, value.ok().map(|x| x.0), why, None).await;
}
