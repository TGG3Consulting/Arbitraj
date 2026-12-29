//! Файл: core/types/cash.rs
//! Что делает: решение 770 — валюта пары биржи (Cash) и «монета + валюта пары» для вызова площадки (Pair).
//! - Base — основная валюта площадки (venue.quote_asset): запись без подписи валюты читается как Base и пишется без неё,
//!   поэтому старые записи равны новым, а JSON одной валюты — байт в байт прежний (приём сети монеты, решение 430).
//! - Named — другая валюта списка биржи. Подпись ставит одна функция настроек (settings/venue_quotes.rs, пакет П0.4).
//! - Token — только в вызове DEX: продать за эту монету сети.
//!
//! Кто вызывает: market.rs, trade.rs, gateway/pending.rs (поля записей); дверь котировок core/ask.rs (пакет П0.2).
//! От чего зависит: market.rs (Asset), alloy-primitives (адрес монеты сети).
//! Настройки: нет.
//!
//! Это стык: менять только через запрос на изменение стыка (docs/AGENTS.md).

use std::ops::Deref;
use std::sync::Arc;

use alloy_primitives::Address;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::market::Asset;

/// Валюта пары на площадке. Читается только вместе с площадкой: Base у разных бирж — разные валюты.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum Cash {
    /// Основная валюта площадки; в JSON поле не пишется.
    #[default]
    Base,
    /// Другая валюта списка биржи: «USDC».
    Named(Arc<str>),
    /// Только в вызове DEX: продать за эту монету сети (тикер, адрес). В коробке: вариант редкий, а Cash лежит по значению
    /// в направлении, котировке и стакане.
    Token(Box<(Arc<str>, Address)>),
}

impl Cash {
    /// Основная ли валюта (поле записи тогда не пишется). Ошибок нет.
    pub fn is_base(&self) -> bool {
        matches!(self, Cash::Base)
    }
}

impl Serialize for Cash {
    /// Named — «USDC», Token — «USDC 0x…». Base полем записи не пишется (skip_serializing_if), сама по себе — null.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Cash::Base => s.serialize_none(),
            Cash::Named(t) => s.serialize_str(t),
            Cash::Token(x) => s.collect_str(&format_args!("{} {}", x.0, x.1)),
        }
    }
}

impl<'de> Deserialize<'de> for Cash {
    /// Обратно к serialize. Ошибки: пустая строка; адрес монеты сети не читается.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Some(text) = Option::<String>::deserialize(d)? else {
            return Ok(Cash::Base);
        };
        if text.is_empty() {
            return Err(D::Error::custom("валюта пары — пустая строка"));
        }
        match text.split_once(" 0x") {
            None => Ok(Cash::Named(text.into())),
            Some((ticker, hex)) => {
                let a = format!("0x{hex}").parse::<Address>().map_err(|e| {
                    D::Error::custom(format!("валюта пары «{text}»: адрес не читается ({e})"))
                })?;
                Ok(Cash::Token(Box::new((ticker.into(), a))))
            }
        }
    }
}

/// Монета и валюта пары для вызова площадки. Поля закрыты: создают только дверь котировок, подписка и адаптеры (сторож
/// tests/ask_door_guard_770.rs, пакет П0.2). Deref: тела адаптеров читают `pair.ticker`, как у монеты.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Pair {
    asset: Asset,
    cash: Cash,
}

impl Pair {
    /// Принимает: монету (тикер площадки), валюту пары. Ошибок нет.
    pub(crate) fn new(asset: Asset, cash: Cash) -> Pair {
        Pair { asset, cash }
    }

    /// Только для тестов: папка tests/ — отдельные программы, `new` им не виден. В работе не звать.
    #[doc(hidden)]
    pub fn for_test(asset: &Asset, cash: Cash) -> Pair {
        Pair::new(asset.clone(), cash)
    }

    /// Только для тестов: пара к основной валюте, монета без адреса. В работе не звать.
    #[doc(hidden)]
    pub fn for_test_coin(ticker: &str) -> Pair {
        Pair::new(Asset { ticker: ticker.into(), chain: None, contract: None }, Cash::Base)
    }

    /// Монета пары. Ошибок нет.
    pub fn asset(&self) -> &Asset {
        &self.asset
    }

    /// Валюта пары. Ошибок нет.
    pub fn cash(&self) -> &Cash {
        &self.cash
    }
}

impl Deref for Pair {
    type Target = Asset;

    fn deref(&self) -> &Asset {
        &self.asset
    }
}

impl std::fmt::Display for Pair {
    /// Имя пары для журнала: у основной валюты — тикер монеты, как до решения 770; у другой — «X/USDC».
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.cash {
            Cash::Base => f.write_str(&self.asset.ticker),
            Cash::Named(t) => write!(f, "{}/{t}", self.asset.ticker),
            Cash::Token(x) => write!(f, "{}/{}", self.asset.ticker, x.0),
        }
    }
}

impl std::fmt::Debug for Pair {
    /// Основная валюта — вид монеты, как до решения 770; другая — рядом с монетой.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.cash.is_base() {
            return std::fmt::Debug::fmt(&self.asset, f);
        }
        let mut d = f.debug_struct("Pair");
        d.field("asset", &self.asset).field("cash", &self.cash);
        d.finish()
    }
}

#[cfg(test)]
#[path = "cash_tests.rs"]
mod tests;
