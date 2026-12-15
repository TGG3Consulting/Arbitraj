//! Файл: gateway/own_money.rs
//! Что делает: решение 533 (шаг 8 плана сетей) — имя сети денег биржи для запросов адаптера без монеты (квота вывода
//! котируемой монеты KuCoin, проверка подключения Kraken): по какой сети биржа выводит валюту сети своего бота.
//! Старая база — venue.bsc_network, как раньше. Новая база — единственное заданное имя своей сети биржи
//! (gateway/own_nets.rs read; у каждой сети свои аккаунты бирж, решение 517 п. 7): одна сеть — её имя; несколько —
//! отказ с причиной (запрос без монеты не знает, чья это сеть), ни одной — как own_nets::read.
//! Кто вызывает: venues/kucoin/withdraw_quota.rs, venues/kraken/account.rs.
//! От чего зависит: gateway/own_nets.rs, settings (store, read).
//! Настройки: venue.bsc_network, venue.<сеть>_network (по площадке) — только чтение.

use crate::settings::read::At;
use crate::settings::store::Store;

use super::errors::{ErrorCode, GatewayError, GatewayResult};
use super::own_nets;

/// Что делает: имя сети денег биржи. Принимает: хранилище, область площадки. Возвращает: имя сети у биржи.
/// Ошибки: NotConfigured — старая база: venue.bsc_network не задана; новая: своих сетей нет или их несколько.
pub fn name(s: &Store, at: At) -> GatewayResult<String> {
    if s.legacy_base() {
        return s.text(own_nets::BSC, at);
    }
    let own = own_nets::read(s, at)?;
    match own.names() {
        [one] => Ok(one.clone()),
        many => Err(GatewayError::new(
            ErrorCode::NotConfigured,
            at.venue.map(|v| crate::core::types::VenueId(v.into())),
            format!(
                "Новая база: у биржи несколько своих сетей ({}) — сеть денег запроса без монеты не выбрать; у каждой \
                 сети свой аккаунт биржи (решения 517 п. 7, 533)",
                many.join(", ")
            ),
        )),
    }
}
