//! Файл: venues/band_low.rs
//! Что делает: решение 688 — что биржа сказала о нижнем пределе цены в отказе на ордер продажи: число из её текста, «предел
//! нарушен, числа нет» или «отказ не об этом». Разбор числа один на все биржи; какой код и какое слово перед числом —
//! знает errors.rs биржи (low).
//! Кто вызывает: venues/<биржа>/errors.rs low, venues/band_sell.rs, тесты.
//! От чего зависит: gateway/errors.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayError};

/// Отказ биржи по отношению к нижнему пределу цены продажи.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Low {
    /// Не наше: другой код, верхний предел, покупка.
    No,
    /// Предел нарушен (или сторона не названа), числа в отказе нет.
    Unnamed,
    /// Предел нарушен, биржа назвала его.
    At(Decimal),
}

impl Low {
    /// Число предела, если биржа его назвала. Ошибок нет.
    pub fn number(self) -> Option<Decimal> {
        match self {
            Low::At(v) => Some(v),
            _ => None,
        }
    }
}

/// Отказ «цена вне диапазона» без числа и без стороны (MEXC, Binance, XT, Gate, CoinEx). Ошибок нет.
pub fn any_price(e: &GatewayError) -> Low {
    if e.code == ErrorCode::PriceOutOfRange {
        Low::Unnamed
    } else {
        Low::No
    }
}

/// Отказ о нижнем пределе с числом сразу после `key`; числа нет или оно не разобрано — Unnamed. Ошибок нет.
pub fn after(e: &GatewayError, key: &str) -> Low {
    number_after(&e.message, key).map_or(Low::Unnamed, Low::At)
}

/// Ответ биржи с этим кодом. `text` — как код пишет errors.rs from_code этой биржи («OKX, код 51138»); местный отказ (сырого
/// ответа нет) — нет. Ошибок нет.
pub fn coded(e: &GatewayError, text: &str) -> bool {
    e.raw.is_some() && e.message.contains(text)
}

/// Что делает: число сразу после слова `key`. Степень (1.26e-05) читается целиком, точка в конце фразы отбрасывается, монета
/// вплотную не мешает. Принимает: текст биржи, слово. Возвращает: None — слова или числа нет, число не больше нуля, внутри
/// него запятая («1,234.5» — не гадаем, что она значит) или следом «%» (это доля, а не цена). Ошибок нет.
pub fn number_after(text: &str, key: &str) -> Option<Decimal> {
    let (_, tail) = text.split_once(key)?;
    let tail = tail.trim_start();
    let is_digit = |i: usize| tail.as_bytes().get(i).is_some_and(u8::is_ascii_digit);
    let mut end = tail.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(tail.len());
    let mantissa = tail[..end].trim_end_matches('.');
    // Степень — только «e», знак и цифра: «0.5 EUR» и «0.5EUR» степенью не считаются.
    let mut power = "";
    if mantissa.len() == end && tail[end..].starts_with(['e', 'E']) {
        let from = end + 1 + usize::from(tail[end + 1..].starts_with(['+', '-']));
        if is_digit(from) {
            let len = tail[from..].find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len() - from);
            end = from + len;
            power = &tail[mantissa.len()..end];
        }
    }
    let rest = &tail[end..];
    if rest.trim_start().starts_with('%') || (rest.starts_with(',') && is_digit(end + 1)) {
        return None;
    }
    let v = if power.is_empty() {
        mantissa.parse().ok()?
    } else {
        Decimal::from_scientific(&format!("{mantissa}{power}")).ok()?
    };
    (v > Decimal::ZERO).then_some(v)
}
