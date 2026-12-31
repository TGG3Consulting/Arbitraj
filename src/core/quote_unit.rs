//! Файл: core/quote_unit.rs
//! Что делает: единица суммы в текстах для человека (аудит Base/Ethereum 28.11.2026): сумма в монете площадки
//! подписывается этой монетой (venue.quote_asset; у base_dex — USDC), сумма газа — тикером газа площадки DEX
//! (dex.gas_ticker), а не всегда « USDT» / « BNB». Деньги в единице учёта (итоги, прибыль) — по-прежнему
//! notify::human::usd. Настройка не задана — подпись валютой сети площадки (решение 530; не задана и она — «валюта
//! сети не задана»): это только подпись, решение здесь не принимается.
//! Кто вызывает: тексты продаж, перегона, возврата и ручных операций (sell.rs, sell_here_ok.rs, relay.rs,
//! relay_reserve.rs, sale_price_text.rs, manual_*.rs, group_notice.rs, low_cash.rs, usdt_*.rs, sieve_audit.rs и др.).
//! От чего зависит: balance_sell_check.rs (quote_of), gas_ticker.rs (at), notify/human.rs (amount, signed_amount).
//! Настройки: venue.quote_asset, dex.gas_ticker (только чтение).

use rust_decimal::Decimal;

use super::engine::Core;
use super::types::VenueId;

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
