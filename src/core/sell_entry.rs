//! Файл: core/sell_entry.rs
//! Что делает: решение 671 — продажа кнопкой остановленной сделки или алерта отдельной работой цикла sell_loop.rs, собранной в куче.
//! Замер 25.12 (sale_depth_tests.rs, сборка бота): кнопка занимала 1 МиБ стека из 2 ещё до продажи — будущее всей продажи копировалось через
//! tokio::spawn и признаки задачи по значению. И цикл начинался внутри первой продажи: её кадры лежали под каждой следующей.
//! Коробка (Job) — кадр команды мал, что бы продажа ни содержала. Исполняет её sell_loop::hop: цикла в новой задаче ещё нет, он
//! начинается здесь, под первой продажей ничего не лежит. Порядок шагов прежний (решение 389).
//!
//! Функции не-async и #[inline(never)], как в sell_next.rs.
//! Кто вызывает: core/{manual, manual_halted}.rs. От чего зависит: sell_loop.rs (Job), sell.rs, manual_relay.rs. Настроек нет.

use super::deal::Deal;
use super::engine::Core;
use super::sell_loop::Job;

/// Кнопка человека: «Продать и перегнать» (`ret`) или «Продать сейчас». Принимает: ядро, сделку. Ошибок нет.
pub fn press(core: &Core, deal: Deal, ret: bool) -> Job {
    if ret { relay(core, deal) } else { button(core, deal) }
}

/// Всё количество по рынку кнопкой.
#[inline(never)]
fn button(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { super::sell::market(&c, deal, super::sell::BUTTON).await })
}

/// Оценка площадок, перегон или продажа.
#[inline(never)]
fn relay(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { super::manual_relay::run(&c, deal).await })
}
