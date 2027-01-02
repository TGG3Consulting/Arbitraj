//! Файл: core/relay_currency.rs.
//! Что делает: перегон застрявшей монеты на площадку в другой валюте (решение 516, шаг 4, часть 2 удаления денежного
//! круга). Раньше выручку с такой цели возвращали путём денежного круга (USDC → USDT, usdt_return_circle_cost.rs); круга
//! и конвертаций больше нет — если выручку с цели нужно вернуть на площадку покупки, а валюта цели другая, цель не
//! годится (причина в хронологию сделки). Цель — площадка покупки, валюта та же, возврат не нужен (usdt_return.mode /
//! флаг сделки) или его считает возврат группы — ограничения нет. На BSC (всё в USDT) ничего не меняется.
//! Кто вызывает: relay.rs, manual_relay.rs.
//! От чего зависит: settlement_market.rs (ticker), cash_return_deal.rs (wanted), manual_price.rs
//! (needs_individual_return).
//! Настройки: venue.quote_asset, usdt_return.mode — только чтение.

use super::deal::Deal;
use super::engine::Core;
use super::types::VenueId;

/// Что делает: причина, по которой цель перегона не годится из-за валюты возврата. Принимает: ядро, сделку, цель.
/// Возвращает: None — годится; Some(текст) — валюта цели другая, а выручку нужно вернуть. Ошибок нет (валюта не
/// прочитана у цели или у площадки покупки — ограничения нет, как раньше у цели без валюты).
pub(super) fn block(core: &Core, deal: &Deal, to: &VenueId) -> Option<String> {
    let buy = &deal.direction.buy_on;
    // Решение 770: со снимком валют путь домой считает relay_target.rs Back. Пока стоит замок обменов — прежний отказ и для такой сделки.
    if to == buy || (deal.cash.is_some() && !super::cash_route::LOCKED) {
        return None;
    }
    let (Ok(there), Ok(home)) = (
        super::settlement_market::ticker(core, to),
        super::settlement_market::ticker(core, buy),
    ) else {
        return None;
    };
    if there == home
        || !super::cash_return_deal::wanted(core, deal)
        || super::manual_price::needs_individual_return(core, deal)
    {
        return None;
    }
    Some(format!(
        "возврат выручки {there} с {} на {} ({home}) невозможен — конвертаций между валютами нет (решение 516)",
        to.0, buy.0
    ))
}
