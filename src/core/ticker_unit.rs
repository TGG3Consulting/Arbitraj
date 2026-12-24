//! Файл: core/ticker_unit.rs
//! Что делает: решение 561 — признак «единица тикера биржи не подтверждена» у присутствия биржи (инцидент FLOKI/Phemex
//! 15.12.2026: Phemex торгует 1000FLOKI, единицу в API не объявляет, бот считал единицу 1). Чем подтверждена единица:
//! Api — адаптер объявил единицу из API площадки (Binance, market_units_per_raw); Owner — число владельца
//! venue.ticker_units (ticker_units.rs); Plain — тикер не вида «цифры + символ монеты» или равен символу токена с узла:
//! как до решения 561, без проверки; Unconfirmed — тикер биржи = десятичные цифры + символ монеты (без учёта регистра;
//! изменение владельца В1, 1000FLOKI, 1000000PIT), а объявления API и числа владельца нет. «Символ монеты» — symbol()
//! токена с узла (unit_symbols.rs); пока он не прочитан или у токена его нет — тикеры того же адреса на других
//! площадках и показное имя монеты (только для признака, не для числа: число из имени не выводится, Р2). Присутствия
//! нет (окно пересборки справочника) — Unknown: проверка цен действует как при Unconfirmed (правка критика П1: не
//! откатываться на показное имя).
//! Признак сам ничего не исключает: он включает проверку расхождения цен (ticker_unit_check.rs) и предел «одна сделка
//! в пути на эту биржу по монете» (В2, `one_in_transit`).
//! Кто вызывает: core/ticker_unit_check.rs, core/coin_ride.rs (admit, blocks_new), api/coins_units.rs (через
//! Core::unit_unconfirmed).
//! От чего зависит: ticker_units.rs, unit_symbols.rs, ticker_index.rs (declared_unit, venue_ticker), trade_ops.rs (вид).
//! Настройки: venue.ticker_units (через ticker_units.rs).

use std::collections::HashSet;
use std::sync::{Mutex, RwLock};

use rust_decimal::Decimal;

use crate::core::types::{Asset, Direction, VenueId};
use crate::gateway::contract::VenueKind;

use super::coin_ride::Ride;
use super::engine::{Core, rd};

/// Память решения 561 в ядре (одно поле Inner): кеш чисел владельца, символы токенов, направления с уже записанным
/// отказом (единственный писатель — ticker_unit_check.rs), пары монета + биржа с уже отправленным уведомлением.
#[derive(Default)]
pub struct Memory {
    pub(super) owner: super::ticker_units::Cache,
    pub(super) symbols: super::unit_symbols::Symbols,
    pub(super) told: RwLock<HashSet<Direction>>,
    pub(super) notified: Mutex<HashSet<(Asset, VenueId)>>,
    /// Решение 622: строки venue.ticker_units с неизвестным бирже тикером, уже записанные в журнал
    /// (ticker_units_typo.rs — единственный писатель).
    pub(super) typos: Mutex<std::collections::BTreeSet<(VenueId, String)>>,
}

/// Чем подтверждена единица тикера присутствия биржи.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Basis {
    /// Адаптер объявил единицу из API площадки.
    Api,
    /// Число владельца (per_raw) из venue.ticker_units.
    Owner(Decimal),
    /// Тикер не вида «цифры + символ монеты» (или равен символу токена) — как до решения 561.
    Plain,
    /// Тикер «цифры + символ монеты», объявления и числа нет.
    Unconfirmed,
    /// Присутствия биржи в карте тикеров нет (окно пересборки справочника): тикер неизвестен. Для проверки цен — как
    /// Unconfirmed (правка П1: не откатываться на показное имя); для предела В2 и пометки «Монет» — нет (тикер не
    /// известен как «цифры + символ»).
    Unknown,
}

/// Что делает: остаток тикера после ведущих десятичных цифр. Принимает: тикер. Возвращает: остаток; None — цифр нет
/// или после них ничего нет. Ошибок нет.
pub fn after_digits(ticker: &str) -> Option<&str> {
    let rest = ticker.trim_start_matches(|c: char| c.is_ascii_digit());
    (rest.len() < ticker.len() && !rest.is_empty()).then_some(rest)
}

/// Что делает: правило В1 без памяти ядра. Принимает: тикер биржи, символ токена с узла (None — не прочитан или его
/// нет), другие имена того же адреса (тикеры других площадок, показное имя). Возвращает: true — признак ставится:
/// остаток после цифр равен символу токена ИЛИ любому другому имени адреса (проверка реализации: символ «$BANANA», на
/// бирже 1000BANANA, на других BANANA). Символ равен тикеру биржи целиком — единица подтверждена, false. Ошибок нет.
pub fn digit_twin(ticker: &str, symbol: Option<&str>, names: &[String]) -> bool {
    let Some(rest) = after_digits(ticker) else {
        return false;
    };
    if symbol.is_some_and(|s| s.eq_ignore_ascii_case(ticker)) {
        return false;
    }
    symbol.is_some_and(|s| s.eq_ignore_ascii_case(rest))
        || names.iter().any(|n| n.eq_ignore_ascii_case(rest))
}

/// Что делает: чем подтверждена единица тикера монеты на площадке v. Принимает: ядро, площадку, монету.
/// Возвращает: None — площадка DEX или неизвестна (признака нет); иначе Basis. Только память. Ошибок нет.
pub fn basis(core: &Core, v: &VenueId, asset: &Asset) -> Option<Basis> {
    if super::trade_ops::kind(core, v).ok()? == VenueKind::Dex {
        return None;
    }
    let others: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(o, _)| o != v)
        .map(|(o, _)| o.clone())
        .collect();
    let (ticker, declared, names) = {
        let index = rd(&core.inner.tickers);
        let Some((ticker, _)) = index.venue_ticker.get(&(v.clone(), asset.clone())) else {
            return Some(Basis::Unknown);
        };
        let declared = [true, false]
            .iter()
            .any(|w| matches!(index.declared_unit(v, asset, *w), Ok(Some(_))));
        let mut names = vec![asset.ticker.clone()];
        for other in others {
            if let Some((t, _)) = index.venue_ticker.get(&(other, asset.clone())) {
                names.push(t.clone());
            }
        }
        (ticker.clone(), declared, names)
    };
    if declared {
        return Some(Basis::Api);
    }
    if let Some(n) = super::ticker_units::of(core, v, asset) {
        return Some(Basis::Owner(n));
    }
    let symbol = super::unit_symbols::get(core, asset).flatten();
    Some(if digit_twin(&ticker, symbol.as_deref(), &names) {
        Basis::Unconfirmed
    } else {
        Basis::Plain
    })
}

/// Что делает: изменение владельца В2 — пока единица тикера площадки продажи не подтверждена (Unconfirmed), по монете
/// не больше одной идущей сделки в пути на эту площадку (докупка и новый вход ждут закрытия первой). Только память, без
/// запросов. Принимает: ядро, направление новой сделки, идущие сделки монеты. Возвращает: причину отказа; None — можно.
/// Ошибок нет.
pub fn one_in_transit(core: &Core, d: &Direction, rides: &[Ride]) -> Option<String> {
    if !rides.iter().any(|r| r.sell_on == d.sell_on) {
        return None;
    }
    if basis(core, &d.sell_on, &d.asset) != Some(Basis::Unconfirmed) {
        return None;
    }
    let ticker = super::ticker_units::venue_ticker(core, &d.sell_on, &d.asset)
        .unwrap_or_else(|| d.asset.ticker.clone());
    Some(format!(
        "{}: единица тикера {ticker} не подтверждена (решение 561) — по монете уже идёт сделка на эту биржу, следующая — после её закрытия; задайте venue.ticker_units",
        d.sell_on.0
    ))
}

impl Core {
    /// Что делает: правка критика П6 — пары монета + биржа, у которых сейчас есть направление в «нет цены» вида
    /// UnitUnconfirmed (отказ по единице тикера). Принимает: ничего. Возвращает: множество. Ошибок нет.
    pub fn unit_refused(&self) -> HashSet<(Asset, VenueId)> {
        rd(&self.inner.spreads)
            .values()
            .filter_map(|v| match &v.state {
                super::signal_types::State::NoPrice(r)
                    if r.kind
                        == super::no_price::NoPriceKind::Own(
                            super::no_price::OwnKind::UnitUnconfirmed,
                        ) =>
                {
                    r.venue.clone().map(|venue| (v.direction.asset.clone(), venue))
                }
                _ => None,
            })
            .collect()
    }

    /// Что делает: признак «единица тикера не подтверждена» присутствия (для /api/coins). Принимает: площадку, монету.
    /// Возвращает: true — Unconfirmed. Ошибок нет.
    pub fn unit_unconfirmed(&self, v: &VenueId, asset: &Asset) -> bool {
        basis(self, v, asset) == Some(Basis::Unconfirmed)
    }
}
