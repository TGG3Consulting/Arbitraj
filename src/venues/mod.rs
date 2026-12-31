//! Файл: venues/mod.rs
//! Что делает: адаптеры площадок. Каждый реализует контракт gateway/contract.rs.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза). Ядро — никогда.
//! От чего зависит: gateway, settings, secrets, storage.
//! Настройки: venue.* по каждой площадке.

pub mod band_low;
pub mod band_price;
pub mod band_sell;
pub mod binance;
pub mod bingx;
pub mod bitget;
pub mod bsc_dex;
pub mod bybit;
pub mod coinex;
pub mod cut_sell;
#[cfg(test)]
mod deep_tests;
pub mod gate;
pub mod htx;
pub mod kraken;
pub mod kucoin;
pub mod kyberswap;
pub mod market_cap;
pub mod mexc;
pub mod okx;
pub mod own_id;
#[cfg(test)]
mod own_id_tests;
pub mod phemex;
pub mod poloniex;
pub mod record_view;
pub mod xt;
