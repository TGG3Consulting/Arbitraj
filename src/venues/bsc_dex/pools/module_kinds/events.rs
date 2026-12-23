//! Файл: venues/bsc_dex/pools/module_kinds/events.rs
//! Что делает: виды, у которых любое событие рынка — перечитать пул целиком (частичной правки нет): причина и отметка
//! «недостоверен». Вынесено из events.rs (Н9, решение 585 ч. 4).
//! Кто вызывает: pools/events.rs (apply). От чего зависит: family_variant.rs, events.rs (Applied). Настроек нет.
use super::super::events::Applied;
use super::super::family_variant::Variant;
use super::super::registry::Entry;

/// Причина перечитывания вида. None — вид не из этого списка. Ошибок нет.
pub(in crate::venues::bsc_dex::pools) fn why(v: Variant) -> Option<&'static str> {
    match v {
        Variant::Antfarm => Some("Изменилось состояние пары Antfarm"),
        _ if v.euler() => Some("Обновился EulerSwap или счёт кредитного оператора"),
        _ if v.book_levels() => Some("Изменились заявки книги (Clober / Lighter / Mangrove)"),
        _ if v.oracle_amm() => Some("Изменилось состояние оракульного AMM (Nabla / BrownFi)"),
        Variant::Stabull => Some("Обновилось состояние Curve Stabull"),
        _ => None,
    }
}

/// Помечает запись недостоверной с причиной why. Ошибок нет.
pub(in crate::venues::bsc_dex::pools) fn apply(e: &mut Entry) -> Applied {
    e.valid = false;
    Applied::Refresh(why(e.family.variant).unwrap_or_default().into())
}
