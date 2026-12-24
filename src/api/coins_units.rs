//! Файл: api/coins_units.rs
//! Что делает: решение 561 — пометки единицы тикера биржи у присутствий в ответе GET /api/coins (и строки одной монеты):
//! `unit_unconfirmed: true` — единица тикера не подтверждена (тикер «цифры + символ монеты», нет объявления API и числа
//! venue.ticker_units — core/ticker_unit.rs); `unit_refused: true` — у направления с этой биржей сейчас «нет цены» из-за
//! расхождения цен по единице (правка критика П6: экрану нужен прежде всего этот список). Поля ставятся только со
//! значением true; от направлений монеты не зависят (замечание Б4).
//! Решение 622: `unit: {basis: "api" | "owner" | "unconfirmed", tokens: "1000" | null}` — единица тикера для показа; поля
//! нет — обычный тикер, единица 1 (core/ticker_unit_view.rs).
//! Кто вызывает: api/coins.rs (list, one).
//! От чего зависит: core (Core::unit_unconfirmed, Core::unit_refused, Core::unit_shown), core/types.
//! Настройки: нет (venue.ticker_units — через ядро).

use serde_json::Value;

use crate::core::Core;
use crate::core::types::{Asset, VenueId};

/// Что делает: ставит пометки в присутствия строк монет. Принимает: ядро, строки (как отдаёт Core::coins_json).
/// Возвращает: ничего. Ошибок нет: строка без разбираемой монеты или площадки пропускается.
pub fn mark<'a>(core: &Core, rows: impl Iterator<Item = &'a mut Value>) {
    let refused = core.unit_refused();
    for row in rows {
        let Ok(asset) = serde_json::from_value::<Asset>(row["asset"].clone()) else {
            continue;
        };
        let Some(list) = row.get_mut("presence").and_then(Value::as_array_mut) else {
            continue;
        };
        for p in list {
            let Some(venue) = p.get("venue").and_then(Value::as_str).map(|v| VenueId(v.to_string()))
            else {
                continue;
            };
            // Признак бывает только у тикера «цифры + символ» (В1) — остальные присутствия ядро не спрашивает.
            let digit = p
                .get("ticker")
                .and_then(Value::as_str)
                .is_some_and(|t| t.starts_with(|c: char| c.is_ascii_digit()));
            let Some(obj) = p.as_object_mut() else { continue };
            // Решение 622 (К24): сколько токенов в единице тикера и откуда известно.
            if let Some(unit) = core.unit_shown(&venue, &asset) {
                obj.insert("unit".into(), serde_json::json!(unit));
            }
            if digit && core.unit_unconfirmed(&venue, &asset) {
                obj.insert("unit_unconfirmed".into(), Value::Bool(true));
            }
            if refused.contains(&(asset.clone(), venue)) {
                obj.insert("unit_refused".into(), Value::Bool(true));
            }
        }
    }
}
