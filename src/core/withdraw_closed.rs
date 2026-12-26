//! Файл: core/withdraw_closed.rs
//! Что делает: решение 685 (владелец 26.12.2026: «делай») — биржа закрыла вывод нашего аккаунта до известного срока (частота запросов).
//! Монета сделки уже на этой бирже, другая площадка лучше продажи здесь больше чем на обычный ход цены за остаток срока — ждать
//! до срока, а не продавать здесь в минус. Ход = σ продажи на цели × √остаток × выручка там (relay_reserve.rs wait_worth): от
//! profit.price_move_k порог не зависит. Лучше на меньшее — продажа здесь по прежним правилам.
//! - left — сколько ещё закрыт вывод: ответ адаптера из памяти (contract.rs withdraw_closed). Не известно — прежнее поведение;
//! - Mark — отметка в сделке, хранится в базе: выход после отказа выбран заново (один раз) и конец ожидания. Конец ставится один раз
//!   и не продлевается: продажа, сорвавшаяся во время ожидания, ведёт к ожиданию до того же срока, а не к продаже в минус;
//! - spent — срок вышел, а вывод снова закрыт: перегона отсюда нет (relay.rs run_as и possible), продажа здесь;
//! - plan — решение «Перегона» после выбора цели: ехать, ждать или продать здесь. Цена здесь не известна — ждать;
//! - again, rechoose — вывод отказан по частоте, срок известен: один раз «Перегон» с начала (executor.rs, relay.rs).
//!
//! Монета и биржа не блокируются, имени биржи здесь нет. Пока идёт ожидание, вывод не запрошен — второго вывода быть не может.
//! Кто вызывает: relay.rs, executor.rs, withdraw_block.rs (left — не начинать покупку), withdraw_closed_{turn,wait,ask}.rs, ledger_load.rs,
//! deal_text.rs, closed_take.rs, notify/press_event_take.rs. От чего зависит: gateway/registry.rs (now), relay.rs (possible),
//! relay_reserve.rs, return_again.rs (held, job), return_ours.rs (on_hand), sell_loop.rs, ledger.rs. Настройки: нет.

use chrono::{DateTime, TimeDelta, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::VenueId;
use crate::gateway::contract::{VenueKind, WithdrawClosed};
use crate::gateway::errors::ErrorCode;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::Core;
use super::op_error::OpError;
use super::relay_reserve::{Est, wait_worth};
use super::sell_loop::Job;
use super::withdraw_closed_seat::Seat;

/// Отметка сделки (шапка).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// После отказа вывода по частоте выход уже выбран заново.
    #[serde(default)]
    pub again: bool,
    /// Конец ожидания; None — не ждали.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
}

/// Что делать «Перегону» с выбранной целью.
pub enum Plan {
    /// Вывод открыт или срок не известен — ехать, как раньше.
    Go,
    /// Ждать до срока; место в очереди ждущих.
    Wait(Seat, DateTime<Utc>),
    /// Продать здесь — причина.
    Here(String),
}

/// Сколько ещё закрыт вывод с площадки. Только память. Возвращает: None — открыт или не известно. Ошибок нет.
pub fn left(core: &Core, venue: &VenueId) -> Option<WithdrawClosed> {
    core.inner.deps.gw.now(venue)?.withdraw_closed()
}

/// Конец ожидания сделки. Ошибок нет.
pub(super) fn until(deal: &Deal) -> Option<DateTime<Utc>> {
    deal.withdraw_closed.as_ref()?.until
}

/// Ждёт ли сделка открытия вывода сейчас (по записи учёта). Ошибок нет.
pub fn waiting(deal: &Deal) -> bool {
    deal.step == Step::Stuck && until(deal).is_some_and(|t| t > Utc::now())
}

/// Ожидание у сделки было и кончилось: просить «Решу сам» уже не о чем. На DEX — нет: там та же команда забирает закрытую продажу
/// (closed_take.rs). Принимает: ядро, сделку. Ошибок нет.
pub fn over(core: &Core, deal: &Deal) -> bool {
    until(deal).is_some() && !waiting(deal) && super::trade_ops::kind(core, &deal.at) == Ok(VenueKind::Cex)
}

/// Застал ли её перезапуск в ожидании: последняя запись сделки раньше конца ожидания. Ошибок нет.
pub fn cut_short(deal: &Deal) -> bool {
    deal.step == Step::Stuck && until(deal).is_some_and(|t| t > deal.updated_at)
}

/// Срок ожидания вышел, а вывод отсюда снова закрыт. Возвращает: причину для хронологии; None — нет. Ошибок нет.
pub fn spent(core: &Core, deal: &Deal) -> Option<String> {
    until(deal).filter(|t| *t <= Utc::now())?;
    left(core, &deal.at)?;
    Some(format!("вывод с {} снова закрыт биржей, а срок ожидания вышел — перегон с неё не делаем (решение 685)", deal.at.0))
}

/// Что делает: решение после выбора цели (шапка). Принимает: ядро, сделку, выручку здесь на том же количестве, что и у цели (None — не
/// известна), оценку цели. Возвращает: Plan. Ошибок нет.
pub fn plan(core: &Core, deal: &Deal, here: Option<Decimal>, e: &Est) -> Plan {
    let now = Utc::now();
    let (seat, end) = match (until(deal), left(core, &deal.at)) {
        (Some(t), _) if t > now => (Seat::take(core, &deal.at), t),
        (_, None) => return Plan::Go,
        (Some(_), Some(_)) => return spent(core, deal).map_or(Plan::Go, Plan::Here),
        (None, Some(c)) => {
            let seat = Seat::take(core, &deal.at);
            let long = TimeDelta::from_std(c.left + c.gap * seat.place()).ok();
            let Some(end) = long.and_then(|d| now.checked_add_signed(d)) else {
                return Plan::Here(format!("вывод с {} закрыт на неизвестно долгий срок", deal.at.0));
            };
            (seat, end)
        }
    };
    // Цена здесь не известна: продать нечем, а цель оценена — ждём.
    let Some(here) = here else {
        return Plan::Wait(seat, end);
    };
    let s = Decimal::new((end - now).num_milliseconds(), 3);
    match wait_worth(here, e, s) {
        Some((more, usual)) if more > usual => Plan::Wait(seat, end),
        got => Plan::Here(format!(
            "вывод с {} закрыт биржей ещё {} с; перегон лучше на {}, обычный ход цены за это время — {}: не ждём (решение 685)",
            deal.at.0,
            s.round(),
            got.map_or("—".into(), |x| h::usd(x.0)),
            got.map_or("не посчитан".into(), |x| h::usd(x.1)),
        )),
    }
}

/// Что делает: можно ли после отказа вывода один раз выбрать выход заново (шапка). Принимает: ядро, сделку, откуда и куда ехали, ошибку
/// вывода. Ошибок нет.
pub fn again(core: &Core, deal: &Deal, (from, to): (&VenueId, &VenueId), e: &OpError) -> bool {
    e.code == Some(ErrorCode::RateLimited)
        && e.withdraw_unsent()
        && deal.withdraw_closed.is_none()
        && left(core, from).is_some()
        && super::relay::possible(core, deal)
        && super::return_again::held(core, deal, (from, to))
}

/// Сделка снова застряла здесь: соседи не видят её в пути, деньги не числятся «в пути», факт счёта читать заново. Ошибок нет.
pub(super) fn parked(deal: &mut Deal) {
    deal.step = Step::Stuck;
    deal.transit_to = None;
    deal.relay_route = None;
    deal.fact_fresh = None;
}

/// Что делает: повторный выбор выхода — «Перегон» с начала продолжением цикла продажи. Отметка сохраняется до любых запросов. Принимает:
/// ядро, сделку, куда ехали, отказ, продавать ли здесь при итоге ≥ 0. Ошибок нет: монет на месте нет — сделка остановлена.
#[inline(never)]
pub fn rechoose(core: &Core, mut deal: Deal, to: &VenueId, e: &OpError, profit_first: bool) -> Job {
    let core = core.clone();
    let why = format!("Вывод на {} не отправлен — биржа закрыла вывод по частоте запросов: {e}", h::venue(&to.0));
    parked(&mut deal);
    deal.withdraw_closed = Some(Box::new(Mark { again: true, until: None }));
    deal.note(format!("{why}. Один раз выбираем выход заново: ждать открытия или продать здесь (решение 685)"));
    Box::pin(async move {
        super::ledger::save(&core, &deal).await;
        let text = format!("{}: {why} — один раз выбираем выход заново", deal.id);
        core.inner.deps.log(Level::Warn, "core.withdraw_closed", Some(&deal.at.0), text, None).await;
        if let Some(deal) = super::return_ours::on_hand(&core, deal, &why).await {
            super::sell_loop::hop(super::return_again::job(&core, deal, profit_first)).await;
        }
    })
}
