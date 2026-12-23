//! Файл: venues/bsc_dex/pools/nabla_idle.rs
//! Что делает: решение 585 ч. 4 — «у DEX Nabla торгуемых пар нет» на экране: причина дописывается к названию DEX в списке
//! интерфейса (dex_rules.rs for_ui). Пара торгуема, если на последнем чтении её лесенка не пуста (nabla_load.rs);
//! причина — последний отказ: у роутера нет пула актива (nabla.rs NO_POOL) или квотер Portal откатил все суммы (предел
//! покрытия пула). Есть хоть одна торгуемая пара — причины нет. Устаревшая цена сюда не входит (dex.oracle_stale).
//! Кто вызывает: pools/nabla.rs verify, pools/nabla_load.rs load (note), pools/dex_rules.rs for_ui (why).
//! От чего зависит: ctx.rs (площадка). Настроек нет; память процесса.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};

use alloy_primitives::Address;

use super::super::ctx::Ctx;

/// Торгуемые пары DEX и последний отказ.
#[derive(Default)]
struct Seen {
    good: HashSet<(Address, Address)>,
    refused: Option<String>,
}

/// По (площадка, id DEX).
static SEEN: LazyLock<Mutex<HashMap<(&'static str, String), Seen>>> = LazyLock::new(Default::default);

/// Что делает: запоминает итог пары. Принимает: окружение, id DEX, пару, причину отказа (None — пара торгуема). Ошибок нет.
pub(super) fn note(ctx: &Ctx, id: &str, pair: (Address, Address), refused: Option<String>) {
    let mut all = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let seen = all.entry((ctx.place.id, id.to_string())).or_default();
    match refused {
        None => {
            seen.good.insert(pair);
        }
        Some(why) => {
            seen.good.remove(&pair);
            seen.refused = Some(why);
        }
    }
}

/// Причина «торгуемых пар нет» для названия DEX. None — отказов не было или торгуемая пара есть. Ошибок нет.
pub(super) fn why(ctx: &Ctx, id: &str) -> Option<String> {
    let all = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let seen = all.get(&(ctx.place.id, id.to_string()))?;
    let refused = seen.refused.as_ref().filter(|_| seen.good.is_empty())?;
    Some(format!("торгуемых пар нет: {refused}"))
}
