//! Файл: core/ride_ahead.rs
//! Что делает: решение 561, пункт Р8 — количество идущей сделки, которое будет продано на площадке продажи B
//! направления, В ЕДИНИЦАХ B. Deal.qty хранится в единицах площадки, где монета сейчас (fills.rs: покупка на A —
//! единицы A; при зачислении qty = зачисленное, at = B). Раньше ride_quote::sell_ahead складывал qty сделок как есть —
//! при единицах A ≠ B (лот биржи, множитель контракта) складывались разные единицы. Теперь: сделка уже на B — её qty;
//! ещё на A (в том числе в пути) — qty переводится закреплёнными единицами её плана (Calc.units_b_per_a в Deal.plan;
//! поля нет или план пуст — тождество, costs_types.rs ordinary_units); монета на третьей площадке (после перегона) —
//! отказ: её единицы к плану не относятся. ratio() не вызывается — новых отказов у монет с единицей 1 нет.
//! Кто вызывает: core/ride_quote.rs (sell_ahead).
//! От чего зависит: core/unit_ratio.rs (UnitRatio::to_sell), core/types (Direction, VenueId), serde_json.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde_json::Value;

use super::unit_ratio::UnitRatio;
use crate::core::types::{Direction, VenueId};

/// Имя поля закреплённых единиц в плане сделки (costs_types.rs Calc.units_b_per_a).
const UNITS: &str = "units_b_per_a";

/// Что делает: закреплённые единицы плана сделки. Принимает: план (Deal.plan). Возвращает: UnitRatio; план Null, не
/// объект или без поля (ручные и старые сделки, тождество не пишется) — IDENTITY. Ошибки: поле есть, но не читается.
pub fn plan_units(plan: &Value) -> Result<UnitRatio, String> {
    match plan.get(UNITS) {
        None | Some(Value::Null) => Ok(UnitRatio::IDENTITY),
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|e| format!("единицы плана идущей сделки не читаются: {e}")),
    }
}

/// Что делает: сколько монет идущей сделки будет продано на её площадке продажи B, в единицах B (вызывающий берёт
/// только сделки с той же B, что у новой сделки; площадка покупки у них может быть другой — решение 405).
/// Принимает: направление ИДУЩЕЙ сделки (Deal.direction), площадку, где её монета (Deal.at), её количество (Deal.qty)
/// и план. Возвращает: at = её B — qty; at = её A — qty × единицы её плана (UnitRatio::to_sell). Ошибки: план не
/// читается, перевод не помещается в Decimal, монета на третьей площадке (перегон) — объём в единицах B не определить.
pub fn on_sell(d: &Direction, at: &VenueId, qty: Decimal, plan: &Value) -> Result<Decimal, String> {
    if at == &d.sell_on {
        return Ok(qty);
    }
    if at == &d.buy_on {
        return plan_units(plan)?.to_sell(qty);
    }
    Err(format!(
        "монеты идущей сделки на площадке {} (не покупки и не продажи направления) — объём впереди в единицах {} не определить",
        at.0, d.sell_on.0
    ))
}

#[cfg(test)]
#[path = "ride_ahead_tests.rs"]
mod tests;
