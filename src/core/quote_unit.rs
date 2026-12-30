//! Файл: core/quote_unit.rs
//! Что делает: единица суммы в текстах для человека (аудит Base/Ethereum 28.11.2026): сумма в монете площадки
//! подписывается этой монетой (venue.quote_asset; у base_dex — USDC), сумма газа — тикером газа площадки DEX
//! (dex.gas_ticker), а не всегда « USDT» / « BNB». Деньги в единице учёта (итоги, прибыль) — по-прежнему
//! notify::human::usd. Настройка не задана — подпись валютой сети площадки (решение 530; не задана и она — «валюта
//! сети не задана»): это только подпись, решение здесь не принимается.
//! Кто вызывает: тексты продаж, перегона, возврата и ручных операций (sell.rs, sell_here_ok.rs, relay.rs,
//! relay_reserve.rs, sale_price_text.rs, manual_*.rs, group_notice.rs, low_cash.rs, usdt_*.rs, sieve_audit.rs и др.).
//! Решение 770: сумма и цена исполнения — сырые, с валютой своей пары (fill, fill_usd, px); валюта — из ордера и снимка сделки, не из настроек.
//! От чего зависит: deal_cash.rs (name), balance_sell_check.rs (quote_of), gas_ticker.rs (at), notify/human.rs (amount, signed_amount).
//! Настройки: venue.quote_asset, dex.gas_ticker (только чтение).

use rust_decimal::Decimal;

use super::deal::Deal;
use super::engine::Core;
use super::types::{Cash, TradeResult, VenueId};

/// Что делает: монета площадки для подписи. Принимает: ядро, площадку. Возвращает: venue.quote_asset; не задана —
/// подпись валюты сети площадки (net_cash::label_venue). Ошибок нет.
pub fn of(core: &Core, v: &VenueId) -> String {
    super::balance_sell_check::quote_of(core, v)
        .unwrap_or_else(|_| super::net_cash::label_venue(core, v))
}

/// Что делает: сумма по модулю в монете площадки: «44.98 USDC». Принимает: ядро, площадку, сумму. Ошибок нет.
pub fn amount(core: &Core, v: &VenueId, d: Decimal) -> String {
    crate::notify::human::amount(d, &of(core, v))
}

/// Что делает: сумма со знаком в монете площадки: «−0.15 USDC». Принимает: ядро, площадку, сумму. Ошибок нет.
pub fn signed(core: &Core, v: &VenueId, d: Decimal) -> String {
    crate::notify::human::signed_amount(d, &of(core, v))
}

/// Решение 770: валюта пары исполнения, если она названа (не основная). Ошибок нет.
pub fn own(r: &TradeResult) -> Option<&str> {
    match &r.request.cash {
        Cash::Base => None,
        Cash::Named(t) => Some(t),
        Cash::Token(x) => Some(&x.0),
    }
}

/// Цена исполнения для текста: «1.0100 USDC»; пара к основной валюте — одно число, как раньше. Ошибок нет.
pub fn px(r: &TradeResult) -> String {
    own(r).map_or_else(|| r.avg_price.to_string(), |c| format!("{} {c}", r.avg_price))
}

/// Валюта исполнения по записи сделки: названная парой, иначе основная из снимка. None — снимка нет. Ошибок нет.
fn cur(deal: &Deal, r: &TradeResult) -> Option<String> {
    own(r).map(str::to_string).or_else(|| super::deal_cash::name(deal, &r.request.venue, &r.request.cash))
}

/// Сумма исполнения (количество × цена) в её валюте. Валюта одна — в монете площадки сделки, как раньше. Принимает: ядро, сделку, исполнение. Ошибок нет.
pub fn fill(core: &Core, deal: &Deal, r: &TradeResult) -> String {
    let u = cur(deal, r).unwrap_or_else(|| of(core, &r.request.venue));
    crate::notify::human::amount(r.filled_qty * r.avg_price, &u)
}

/// То же там, где подпись всегда была «USDT». Ошибок нет.
pub fn fill_usd(deal: &Deal, r: &TradeResult) -> String {
    let u = cur(deal, r).unwrap_or_else(|| "USDT".into());
    crate::notify::human::amount(r.filled_qty * r.avg_price, &u)
}

/// Что делает: тикер газа площадки для подписи. Принимает: ядро, площадку DEX. Возвращает: dex.gas_ticker; не задан —
/// None (подпись без выдуманной монеты). Ошибок нет.
pub fn gas(core: &Core, v: &VenueId) -> Option<String> {
    super::gas_ticker::at(&core.inner.deps.settings, v).ok()
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    use crate::notify::human::{amount, signed_amount};

    #[test]
    fn unit_of_venue_is_printed_as_given() {
        assert_eq!(amount(Decimal::new(-4498, 2), "USDC"), "44.98 USDC");
        assert_eq!(signed_amount(Decimal::new(-15, 2), "USDC"), "−0.15 USDC");
        assert_eq!(signed_amount(Decimal::new(9, 2), "USDT"), "+0.09 USDT");
        assert_eq!(
            amount(Decimal::new(9, 2), "USDT"),
            crate::notify::human::usd(Decimal::new(9, 2))
        );
    }
}
