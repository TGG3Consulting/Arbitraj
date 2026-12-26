//! Файл: core/withdraw_closed_turn.rs
//! Что делает: решение 685 — ветки «Перегона» и исполнителя для закрытого вывода, собранные в куче. Функции не-async и не встраиваются:
//! будущее, созданное прямо в run_as, занимало бы место в его кадре стека и на путях, где вывод открыт (критика О-1; сторожа
//! tests/return_again_stack_681.rs, return_depth_stack_682.rs, core_exec_range_stack.rs). Нет ветки — сделка не копируется.
//! - early — в начале «Перегона»: человек просил решить самому; ожидание отбыто, а вывод снова закрыт;
//! - asked — просьба пришла, пока считали; gate — цель выбрана: ждать, продать здесь или ехать;
//! - retry — повторный выбор после отказа; recover — сверка счетов после отказа первого вывода.
//!
//! Кто вызывает: relay.rs, executor.rs (retry). От чего зависит: withdraw_closed.rs, withdraw_closed_{wait,ask}.rs, relay_here.rs,
//! relay_part.rs, relay_reserve.rs, withdraw_recovery.rs, sell_loop.rs. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::VenueId;

use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;
use super::relay_part::Cap;
use super::relay_reserve::Est;
use super::sell_loop::{Job, hop};
use super::withdraw_closed::{Plan, plan, rechoose, spent};

/// Продажа здесь по правилам «Перегона» с пределом части `cap`. Ошибок нет.
#[inline(never)]
fn here(core: &Core, deal: &Deal, why: String, profit_first: bool, cap: Option<Cap>) -> Job {
    let (core, deal) = (core.clone(), deal.clone());
    Box::pin(async move {
        let sale = super::relay_here::sell_here_as(&core, deal, &why, profit_first);
        super::relay_part::scoped(cap, sale).await
    })
}

/// Начало «Перегона» (шапка). Принимает: ядро, сделку, продавать ли здесь при итоге ≥ 0. Возвращает: чем заняться вместо него; None —
/// продолжать. Ошибок нет.
#[inline(never)]
pub fn early(core: &Core, deal: &Deal, profit_first: bool) -> Option<Job> {
    asked(core, deal).or_else(|| spent(core, deal).map(|why| here(core, deal, why, profit_first, None)))
}

/// Просьба человека решить самому — обычный алерт. Возвращает: None — не просили. Ошибок нет.
#[inline(never)]
pub fn asked(core: &Core, deal: &Deal) -> Option<Job> {
    let who = super::withdraw_closed_ask::take(core, &deal.id)?;
    let (core, deal) = (core.clone(), deal.clone());
    Some(Box::pin(async move { super::withdraw_closed_wait::human(&core, deal, &who).await }))
}

/// Цель выбрана, вывод отсюда закрыт (withdraw_closed.rs plan). Принимает: ядро, сделку, выручку здесь на количестве цели, цель с её
/// оценкой, предел части, продавать ли здесь при итоге ≥ 0. Возвращает: ожидание или продажу здесь; None — ехать. Ошибок нет.
#[inline(never)]
pub fn gate(core: &Core, deal: &Deal, on: Option<Decimal>, (to, e): (&VenueId, &Est), cap: &Option<Cap>, profit_first: bool) -> Option<Job> {
    match plan(core, deal, on, e) {
        Plan::Go => None,
        Plan::Wait(seat, end) => {
            let job = super::withdraw_closed_wait::begin(core, deal.clone(), (seat, end), to, profit_first);
            Some(Box::pin(hop(job)))
        }
        Plan::Here(why) => Some(here(core, deal, why, profit_first, cap.clone())),
    }
}

/// Повторный выбор выхода после отказа по частоте (withdraw_closed.rs again уже разрешил). Принимает: ядро, сделку, куда ехали, отказ,
/// продавать ли здесь при итоге ≥ 0. Ошибок нет.
#[inline(never)]
pub fn retry(core: &Core, deal: &Deal, to: &VenueId, e: &OpError, profit_first: bool) -> Job {
    Box::pin(hop(rechoose(core, deal.clone(), to, e, profit_first)))
}

/// Первый вывод отклонён после ожидания — сверка счетов, как в executor.rs. Принимает: ядро, сделку, отказ. Ошибок нет.
#[inline(never)]
pub fn recover(core: &Core, deal: &Deal, e: &OpError) -> Job {
    let (core, mut deal, why) = (core.clone(), deal.clone(), e.to_string());
    deal.note(format!("Перевод не состоялся: {why}"));
    Box::pin(async move { super::withdraw_recovery::start(&core, deal, &why).await })
}
