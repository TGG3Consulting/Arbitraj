//! Файл: venues/bsc_dex/pools/router_only.rs
//! Что делает: решение 625 (К31) — признак пары V2 «принимает обмен только от своего роутера» (BabyDogeSwap: pair.swap не от
//! роутера DEX откатывается «Not Allowed» при любой комиссии — запись tests/data/router_only_625). Признак — свойство пары и
//! роутера: рядом лежат адрес dex.router и хеш его кода, на которых он установлен. Ставит его только факт симуляции
//! (check/quoter_fee_router.rs): прямой обмен откатился, а обмен через dex.router на том же блоке прошёл. Имя DEX не смотрится.
//! Снимает прямой обмен, прошедший на той же стороне. Одна пара о других парах своей DEX не говорит.
//! Что даёт: шаг исполнителя через такую пару не строится (exec/executor/entry.rs fits, fits_ok, route_fit.rs) — ни сделкой, ни
//! кругом; обмен своим роутером с кошелька идёт как раньше. Признака нет — всё как раньше.
//! Горячий путь читает снимок (ArcSwap): без замка, без копий и без запросов. Хранится в памяти: после запуска признаков нет до
//! первой фоновой проверки (check/router_scan.rs).
//! Кто вызывает: check/{quoter_fee_router, router_scan}.rs, exec/executor/{entry, route_fit}.rs, тесты.
//! От чего зависит: pools/pool_note.rs (причина на экране «Монеты»), core/types (PoolRef), arc-swap.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use alloy_primitives::{Address, B256};
use arc_swap::ArcSwap;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::pool_note;

/// Причина — на экране и в отказе шага исполнителя.
pub const WHY: &str = "пара принимает обмен только от своего роутера";
/// Вид причины в pool_note.rs.
const NOTE: &str = "router_only";

/// На чём установлен признак: роутер DEX, хеш его кода, токен входа стороны и блок симуляций.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub router: Address,
    pub code: B256,
    pub token_in: Address,
    pub block: u64,
}

/// Площадка → пара → признак.
type Marks = HashMap<&'static str, HashMap<PoolRef, Mark>>;

static MARKS: LazyLock<ArcSwap<Marks>> = LazyLock::new(ArcSwap::default);

/// Стоит ли признак (горячий путь). Принимает: площадку DEX (ctx.place.id), пул. Ошибок нет.
pub fn on(venue: &'static str, r: &PoolRef) -> bool {
    MARKS.load().get(venue).is_some_and(|m| m.contains_key(r))
}

/// Признак пары. None — нет. Ошибок нет.
pub fn get(venue: &'static str, r: &PoolRef) -> Option<Mark> {
    MARKS.load().get(venue)?.get(r).copied()
}

/// Ставит признак и причину на экран. Возвращает: true — признака не было либо сменился роутер или его код (для журнала).
/// Ошибок нет.
pub fn set(ctx: &Ctx, r: &PoolRef, mark: Mark) -> bool {
    let was = MARKS.rcu(|m| {
        let mut m = Marks::clone(m);
        m.entry(ctx.place.id).or_default().insert(r.clone(), mark);
        Arc::new(m)
    });
    pool_note::set(ctx, r, NOTE, mark.block as i64, WHY.to_string());
    let was = was.get(ctx.place.id).and_then(|m| m.get(r));
    was.is_none_or(|w| (w.router, w.code) != (mark.router, mark.code))
}

/// Прямой обмен стороны `token_in` прошёл: признак, установленный на этой стороне, снимается. Возвращает: true — снят.
/// Ошибок нет.
pub fn clear(ctx: &Ctx, r: &PoolRef, token_in: Address) -> bool {
    if get(ctx.place.id, r).is_none_or(|m| m.token_in != token_in) {
        return false;
    }
    MARKS.rcu(|m| {
        let mut m = Marks::clone(m);
        if let Some(pools) = m.get_mut(ctx.place.id) {
            pools.remove(r);
        }
        Arc::new(m)
    });
    pool_note::clear(ctx, r, NOTE);
    true
}
