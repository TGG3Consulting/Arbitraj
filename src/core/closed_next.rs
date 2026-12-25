//! Файл: core/closed_next.rs
//! Что делает: решение 670 — продолжения закрытой продажи Ethereum, вернувшейся ядру, собранные в коробку для цикла sell_loop.rs (как
//! sell_next.rs, решение 389): повтор по её правилу (closed_rule.rs), сам возврат, вошедшая позже попытка. Вызванные вложенно, они
//! переполняли стек рабочего потока: в кадре возврата лежали будущие всех шести продолжений сразу, а под ним — новая продажа.
//! Функции не-async и #[inline(never)]: будущее собирается в куче, вне кадра вызывающего, а исполняется после его возврата.
//! Кто вызывает: core/queue_wait.rs (back), core/closed_wait.rs (again, stuck), core/closed_late.rs (filled) — через sell_loop::hop.
//! От чего зависит: sell_loop.rs (Job), closed_wait.rs, closed_term.rs, sell.rs, stuck.rs, manual_sell.rs, manual_relay.rs,
//! remain_fact.rs, risk_count.rs (auto). Настроек нет.

use tokio::time::Instant;

use crate::core::types::TradeResult;
use crate::gateway::closed_sale::Why;

use super::closed_rule::Rule;
use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;
use super::remeasure::Guard;
use super::risk_count::auto;
use super::sell_loop::Job;
use super::stuck_reason::StuckReason;

/// Продажа вернулась ядру (closed_wait::sale). Принимает: ядро, сделку, ошибку адаптера, причину продажи, почему вернул. Ошибок нет.
#[inline(never)]
pub fn back(core: &Core, deal: Deal, e: &OpError, why: &str, reason: Why) -> Job {
    let (c, e, why) = (core.clone(), e.clone(), why.to_string());
    Box::pin(async move { super::closed_wait::sale(&c, deal, &e, &why, reason).await })
}

/// Снова продать по правилу `rule`. Принимает: ядро, сделку, ошибку, причину продажи, правило. Ошибок нет.
pub fn again(core: &Core, deal: Deal, e: &OpError, why: &str, rule: Rule) -> Job {
    match rule {
        Rule::Button => button(core, deal),
        Rule::Relay => relay(core, deal),
        Rule::Entry(Guard::MaxLoss(_)) => after_relay(core, deal),
        Rule::Entry(_) => entry(core, deal),
        Rule::Market(g) => market(core, deal, why, g),
        Rule::Mode(g) => match super::closed_term::left(core, &deal, g) {
            Some(term) => wait(core, deal, term),
            None => mode(core, deal, StuckReason::of_sell(e)),
        },
    }
}

/// Кнопка человека — снова всё по рынку кнопкой (признак ручной команды остаётся).
#[inline(never)]
pub fn button(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { super::manual_sell::again(&c, deal).await })
}

/// Часть «Продать и перегнать» — снова оценка площадок. Перегон увозит всё количество сделки, поэтому сначала — сколько её монет на
/// кошельке: прежняя попытка могла войти.
#[inline(never)]
pub fn relay(core: &Core, mut deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move {
        deal.note("кнопка: продажа части не вошла в блок, газ не потрачен — снова оценка площадок (решение 670)");
        if Box::pin(super::remain_fact::reconcile(&c, &mut deal)).await {
            super::sell_loop::hop(super::sell_entry::relay(&c, deal)).await
        }
    })
}

/// Продажа на цели перегона: выгодно — продать, иначе режим.
#[inline(never)]
pub fn after_relay(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { auto(Box::pin(super::sell::sell_after_relay(&c, deal))).await })
}

/// Первая продажа: выгодно — продать, иначе режим.
#[inline(never)]
pub fn entry(core: &Core, deal: Deal) -> Job {
    let c = core.clone();
    Box::pin(async move { auto(super::sell_entry::first(&c, deal)).await })
}

/// По рынку с тем же порогом пере-замера.
#[inline(never)]
pub fn market(core: &Core, deal: Deal, why: &str, g: Guard) -> Job {
    let (c, why) = (core.clone(), why.to_string());
    Box::pin(async move { auto(Box::pin(super::sell::market_guarded(&c, deal, &why, g))).await })
}

/// «Ожидание» до прежнего срока `term` (closed_term::left).
#[inline(never)]
pub fn wait(core: &Core, deal: Deal, term: (Instant, u64)) -> Job {
    let c = core.clone();
    Box::pin(async move { auto(super::closed_term::go_on(&c, deal, term)).await })
}

/// Режим застрявшей монеты; повторное «Монета застряла» не шлётся.
#[inline(never)]
pub fn mode(core: &Core, deal: Deal, why: StuckReason) -> Job {
    let (c, known) = (core.clone(), super::closed_wait::known(&deal));
    Box::pin(async move { super::closed_wait::quietly(known, auto(super::stuck::handle(&c, deal, why))).await })
}

/// Прежняя попытка вошла после перестройки цепи — учёт продажи. Принимает: ядро, сделку, её итог, причину. Ошибок нет.
#[inline(never)]
pub fn filled(core: &Core, deal: Deal, r: TradeResult, why: &'static str) -> Job {
    let c = core.clone();
    Box::pin(async move { super::sell::filled(&c, deal, r, why).await })
}
