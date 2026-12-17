//! Файл: venues/bsc_dex/tokens_convert.rs
//! Что делает: решение 571 (проект 4.9а «Окружение convert_quoting») — токены окружения обмена выручки: та же подписка
//! и кэш decimals, что у рынка (общие Arc — без копий и запросов к узлу), но usdt() отдаёт валюту обмена
//! dex_dex.proceeds_token (адрес из настройки ядра), а не venue.quote_asset: котировка и сделка «база → валюта» идут
//! существующими путями (quote::Quoting::quote, exec::trade::trade), целью маршрута становится валюта обмена.
//! Кто вызывает: venue_convert.rs.
//! От чего зависит: tokens.rs (поле anchor).
//! Настройки: нет (валюту передаёт ядро — dex_dex.proceeds_token).

use alloy_primitives::Address;

use super::tokens::Tokens;

impl Tokens {
    /// Что делает: копия с якорем — usdt() = `currency`. Принимает: адрес валюты обмена. Ошибок нет.
    pub fn anchored(&self, currency: Address) -> Tokens {
        let mut t = self.clone();
        t.anchor = Some(currency);
        t
    }
}
