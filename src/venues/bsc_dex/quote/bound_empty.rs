//! Файл: venues/bsc_dex/quote/bound_empty.rs
//! Что делает: решение 632 — пул V3, который в сторону обмена не отдаёт ничего (barren), в прямые верха прибыли
//! (frozen_upper.rs) не берётся: пустой пул с ценой у края диапазона давал курс больше Decimal, и верх всей стороны не
//! строился (Ethereum: покупка на DEX у всех 8 кандидатов записи Т11).
//! Доказательство — по состоянию, не по переполнению. Модель обмена бота — math/swap_cl.rs walk: активная ликвидность L
//! меняется только на установленном тике карты. L = 0 и в сторону обмена таких тиков нет ⇒ L = 0 на каждом шаге; шаг при
//! L = 0 (math/swap_step.rs step_v3): вход 0, выход 0, комиссия 0, цена идёт до цели ⇒ сумма выхода 0 при любом входе, и
//! обмен кончается неисполненным (предел цены или конец прочитанных слов — за ними котировка бота не считается).
//! Маршрут через такой пул невозможен, поэтому без него верх остаётся верхом. Непустой пул не исключается никогда: его
//! переполнение по-прежнему отключает верх.
//! Отсев 372 (quote/bound.rs rate_bound) пулы не исключает: он действует и без size.bound_mode, а его ответ «не действует»
//! здесь сменился бы отсевом кандидатов.
//! Кто вызывает: venues/bsc_dex/frozen_upper.rs, тесты.
//! От чего зависит: quote/bound_gas.rs (white), pools/{registry, ticks}.rs, quote/mod.rs (Quoting).
//! Настройки: нет.

use alloy_primitives::Address;

use crate::core::types::PoolState;

use super::super::pools::registry::Entry;
use super::Quoting;
use super::bound_gas::white;

/// Что делает: доказано ли, что пул не отдаёт ничего при входе токеном `token_in` (см. шапку). Принимает: запись пула,
/// токен входа. Возвращает: true — только у V3 из белого списка с прочитанным словом текущего тика. Ошибок нет.
pub fn barren(e: &Entry, token_in: Address) -> bool {
    let PoolState::V3 {
        liquidity: 0, tick, ..
    } = &e.pool.state
    else {
        return false;
    };
    let Some(map) = e.ticks.as_ref().filter(|m| m.covers(*tick)) else {
        return false;
    };
    // Как math/swap_cl.rs next_tick: токен0 → токен1 — тики не выше текущего, обратно — выше.
    let ahead = if token_in == e.pool.token0 {
        map.ticks.range(..=*tick).next()
    } else {
        map.ticks.range(*tick + 1..).next()
    };
    ahead.is_none() && white(e)
}

/// Пулы пары в обеих ориентациях. Ошибок нет.
pub fn pair(q: &Quoting, a: Address, b: Address) -> Vec<Entry> {
    let mut v = q.reg.by_pair(a, b);
    v.extend(q.reg.by_pair(b, a));
    v
}

/// Пулы пары без тех, что ничего не отдают в сторону обмена: продажа меняет a → b, покупка b → a. Ошибок нет.
pub fn giving(q: &Quoting, a: Address, b: Address, sell: bool) -> Vec<Entry> {
    let mut v = pair(q, a, b);
    v.retain(|e| !barren(e, if sell { a } else { b }));
    v
}
