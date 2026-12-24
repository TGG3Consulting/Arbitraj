//! Файл: venues/bsc_dex/pools/router_only.rs
//! Что делает: решение 625 (К31) — признак пары V2 «принимает обмен только от своего роутера» (BabyDogeSwap: pair.swap не от
//! роутера DEX откатывается «Not Allowed» при любой комиссии — запись tests/data/router_only_625). Признак — свойство пары и
//! роутера: рядом лежат адрес dex.router и хеш его кода, на которых он установлен. Ставит его только факт симуляции
//! (check/quoter_fee_router.rs): прямой обмен откатился, а обмен через dex.router на том же блоке прошёл. Имя DEX не смотрится.
//! Признак держится по сторонам (токен входа): прямой обмен, прошедший на стороне, снимает её, не осталось ни одной — пара
//! открыта. Закрыта хоть одна — закрыт весь шаг исполнителя. Одна пара о других парах своей DEX не говорит.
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

/// Площадка → пара → закрытые стороны (не пусто).
type Marks = HashMap<&'static str, HashMap<PoolRef, Vec<Mark>>>;

static MARKS: LazyLock<ArcSwap<Marks>> = LazyLock::new(ArcSwap::default);

/// Стоит ли признак (горячий путь). Принимает: площадку DEX (ctx.place.id), пул. Ошибок нет.
pub fn on(venue: &'static str, r: &PoolRef) -> bool {
    MARKS.load().get(venue).is_some_and(|m| m.contains_key(r))
}

/// Закрытые стороны пары; пусто — признака нет. Ошибок нет.
pub fn sides(venue: &'static str, r: &PoolRef) -> Vec<Mark> {
    let all = MARKS.load();
    all.get(venue).and_then(|m| m.get(r)).cloned().unwrap_or_default()
}

/// Закрывает сторону mark.token_in и ставит причину на экран. Возвращает: true — признака у пары не было либо сменился роутер
/// или его код (для журнала). Ошибок нет.
pub fn set(ctx: &Ctx, r: &PoolRef, mark: Mark) -> bool {
    let was = MARKS.rcu(|m| {
        let mut m = Marks::clone(m);
        let list = m.entry(ctx.place.id).or_default().entry(r.clone()).or_default();
        list.retain(|x| x.token_in != mark.token_in);
        list.push(mark);
        Arc::new(m)
    });
    pool_note::set(ctx, r, NOTE, mark.block as i64, WHY.to_string());
    let was = was.get(ctx.place.id).and_then(|m| m.get(r));
    was.is_none_or(|l| l.iter().all(|w| (w.router, w.code) != (mark.router, mark.code)))
}

/// Прямой обмен стороны `token_in` прошёл — она открыта. Возвращает: true — закрытых сторон не осталось, признак снят. Ошибок нет.
pub fn clear(ctx: &Ctx, r: &PoolRef, token_in: Address) -> bool {
    if !on(ctx.place.id, r) {
        return false;
    }
    MARKS.rcu(|m| {
        let mut m = Marks::clone(m);
        if let Some(pools) = m.get_mut(ctx.place.id)
            && let Some(list) = pools.get_mut(r)
        {
            list.retain(|x| x.token_in != token_in);
            if list.is_empty() {
                pools.remove(r);
            }
        }
        Arc::new(m)
    });
    let open = !on(ctx.place.id, r);
    if open {
        pool_note::clear(ctx, r, NOTE);
    }
    open
}
