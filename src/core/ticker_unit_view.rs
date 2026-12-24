//! Файл: core/ticker_unit_view.rs
//! Что делает: решение 622 (К24, хвост решения 561) — единица тикера биржи для экрана «Монеты»: сколько токенов
//! контракта в одной единице тикера и откуда это известно (объявление API биржи, число владельца venue.ticker_units)
//! или что единица не подтверждена. На торговлю не влияет: порядок тот же, что у ticker_unit.rs basis.
//! Кто вызывает: api/coins_units.rs.
//! От чего зависит: ticker_unit.rs (basis, Basis), ticker_units.rs (число владельца), ticker_index.rs (объявление).
//! Настройки: venue.ticker_units (через ticker_units.rs).

use rust_decimal::Decimal;
use serde::Serialize;

use crate::core::types::{Asset, VenueId};

use super::engine::{Core, rd};
use super::ticker_unit::{Basis, after_digits, basis};

/// Единица тикера присутствия для экрана.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitShown {
    /// "api" — объявила биржа; "owner" — число владельца; "unconfirmed" — не подтверждена.
    pub basis: &'static str,
    /// Токенов контракта в одной единице тикера; None — не подтверждена.
    pub tokens: Option<Decimal>,
}

/// Что делает: что показать по виду подтверждения. Принимает: вид, единицу API (per_raw), начинается ли тикер с цифр.
/// Возвращает: None — показывать нечего (обычный тикер, единица 1 у тикера без цифр). Ошибок нет.
pub fn shown(b: &Basis, api: Option<Decimal>, digits: bool) -> Option<UnitShown> {
    let (basis, per_raw) = match b {
        Basis::Api => ("api", api?),
        Basis::Owner(n) => ("owner", *n),
        Basis::Unconfirmed => return Some(UnitShown { basis: "unconfirmed", tokens: None }),
        Basis::Plain | Basis::Unknown => return None,
    };
    let tokens = Decimal::ONE.checked_div(per_raw)?.normalize();
    (digits || tokens != Decimal::ONE).then_some(UnitShown { basis, tokens: Some(tokens) })
}

impl Core {
    /// Что делает: единица тикера присутствия для /api/coins. Принимает: площадку, монету. Возвращает: None — DEX,
    /// присутствия нет или показывать нечего. Только память. Ошибок нет.
    pub fn unit_shown(&self, v: &VenueId, asset: &Asset) -> Option<UnitShown> {
        let ticker = super::ticker_units::venue_ticker(self, v, asset)?;
        let digits = after_digits(&ticker).is_some();
        let api = {
            let index = rd(&self.inner.tickers);
            [false, true].iter().find_map(|w| index.declared_unit(v, asset, *w).ok().flatten())
        };
        // У обычного тикера без объявления и без числа владельца basis не спрашивается: ответ был бы Plain.
        if !digits && api.is_none() && super::ticker_units::of(self, v, asset).is_none() {
            return None;
        }
        shown(&basis(self, v, asset)?, api, digits)
    }
}
