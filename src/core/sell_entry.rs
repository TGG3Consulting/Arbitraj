//! Файл: core/sell_entry.rs
//! Что делает: решение 671 — начало продажи по кнопке и «Вернуть боту» отдельной работой цикла sell_loop.rs, собранной в куче.
//! Замер 25.12 (sale_depth_tests.rs): кнопка «Продать и перегнать» с повтором части занимала 6,7 МиБ стека в отладочной сборке, а в сборке бота
//! 1 МиБ из 2 уходил ещё до продажи — будущее всей продажи копировалось через tokio::spawn и признаки задачи по значению. И цикл
//! начинался внутри первой продажи: её кадры лежали под каждой следующей.
//! - Продажа кнопкой, оценка площадок и первая продажа — коробки (Job): кадр вызывающего мал, что бы продажа ни содержала.
//! - Их исполняет sell_loop::hop: цикла ещё нет — начинается здесь, под первой продажей ничего не лежит; цикл есть — работа идёт
//!   после возврата вызывающего. Вызов hop — последнее действие вызывающего или задачи, порядок шагов прежний (решение 389).
//!
//! Функции не-async и #[inline(never)], как в sell_next.rs.
//! Кто вызывает: core/{manual, manual_halted, manual_price_exec, manual_return, manual_relay, manual_sell, credit_visible_resume,
//! closed_next}.rs. От чего зависит: sell_loop.rs (Job), sell.rs, manual_relay.rs. Настроек нет.

use crate::core::types::VenueId;

use super::deal::Deal;
use super::engine::Core;
use super::sell::BUTTON;
use super::sell_loop::Job;

/// Всё количество по рынку кнопкой. Принимает: ядро, сделку. Ошибок нет.
#[inline(never)]
pub fn button(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { super::sell::market(&c, deal, BUTTON).await })
}

/// Доступная часть кнопкой под пределом `cap` (relay_part.rs); `split` — часть решения 661. Ошибок нет.
#[inline(never)]
pub fn part(core: &Core, deal: Deal, cap: rust_decimal::Decimal, split: bool) -> Job {
    let c = core.clone();
    Box::pin(async move { super::relay_part::market(&c, deal, cap, split).await })
}

/// «Продать и перегнать»: оценка площадок, перегон или продажа. Ошибок нет.
#[inline(never)]
pub fn relay(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { super::manual_relay::run(&c, deal).await })
}

/// Перегон на `to` после оценки площадок и продажа там: кадра самой оценки под ним нет. Ошибок нет.
#[inline(never)]
pub fn away(core: &Core, deal: Deal, to: VenueId) -> Job {
    let c = core.clone();
    Box::pin(async move { super::manual_relay::relay_to(&c, deal, to, true).await })
}

/// Кнопка человека: «Продать и перегнать» (`ret`) или «Продать сейчас». Ошибок нет.
pub fn press(core: &Core, deal: Deal, ret: bool) -> Job {
    if ret { relay(core, deal) } else { button(core, deal) }
}

/// Первая продажа: выгодно — продать, иначе режим застрявшей монеты. Ошибок нет.
#[inline(never)]
pub fn first(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { super::sell::sell_or_stuck(&c, deal).await })
}
