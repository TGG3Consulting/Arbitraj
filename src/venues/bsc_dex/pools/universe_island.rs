//! Файл: venues/bsc_dex/pools/universe_island.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, таблица A5, Б6) — предотбор вселенной: курс пула — от любой
//! монеты с курсом (якорь и ликвидные монеты сети получают курс первыми — волна 0 хабов, universe_waves.rs; дальше курс
//! идёт по подключённым пулам, universe_screen.rs Prices); пул, у которого после конца прохода волн (повторная оценка
//! не оценённых, universe_live.rs) нет курса ни у одного токена, — ОСТРОВ: пути ни к одной ликвидной монете нет, его
//! выручку не обменять. Остров спит в uni_sleep (universe_store.rs set_sleep) — будит событие добавления ликвидности
//! (universe_wake.rs), как спящих ниже порога; UniStatus.islands — ТЕКУЩЕЕ число островов (М2): множество ключей по
//! площадке, остров, дошедший до подключения (universe_attach.rs → woke), из него уходит. Пул, у
//! которого курс есть, но подключение не удалось (узел), — остаётся в повторе, как раньше. Порог
//! dex.min_pool_liquidity_usd — прежний.
//! Кто вызывает: pools/universe_live.rs (конец прохода волн).
//! От чего зависит: parts_universe.rs (Universe: prices, status), pools/universe_store.rs, ctx.rs.
//! Настройки: нет своих.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::universe::KIND;
use super::universe_store::{self as store, UniPool};

/// Что делает: разделить остаток повторной оценки конца прохода (см. шапку): острова — спать, прочие — в повтор.
/// Принимает: окружение служб, вселенную, остаток. Возвращает: пулы в повтор. Ошибок нет (сбой записи — журнал).
pub async fn split(ctx: &Ctx, u: &Universe, left: Vec<UniPool>) -> Vec<UniPool> {
    let (islands, keep): (Vec<UniPool>, Vec<UniPool>) =
        left.into_iter().partition(|p| u.prices.get(&p.token0).is_none() && u.prices.get(&p.token1).is_none());
    if islands.is_empty() {
        return keep;
    }
    if let Err(e) = store::set_sleep(ctx, &islands).await {
        ctx.log(Level::Warn, KIND, e.message, None).await;
    }
    let n = {
        let mut g = ISLANDS.lock().unwrap_or_else(|e| e.into_inner());
        let set = g.entry(ctx.place.id).or_default();
        set.extend(islands.iter().map(|p| p.key()));
        set.len()
    };
    u.note(|s| s.islands = n);
    keep
}

/// Острова по площадкам (ключи пулов) — текущее число на экране.
static ISLANDS: LazyLock<Mutex<HashMap<&'static str, HashSet<String>>>> = LazyLock::new(Default::default);

/// Что делает: пулы `list` дошли до подключения — из островов уходят (М2). Принимает: площадку, вселенную, пулы.
/// Ошибок нет.
pub fn woke(venue: &'static str, u: &Universe, list: &[UniPool]) {
    let n = {
        let mut g = ISLANDS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(set) = g.get_mut(venue) else { return };
        let before = set.len();
        list.iter().for_each(|p| {
            set.remove(&p.key());
        });
        if set.len() == before {
            return;
        }
        set.len()
    };
    u.note(|s| s.islands = n);
}
