//! Файл: core/ticker_units.rs
//! Что делает: решение 561 — число владельца «токенов контракта в одной единице тикера биржи» из настройки
//! venue.ticker_units (область «площадка», строки ТИКЕР=ЧИСЛО) для монеты на бирже. Только память: значение берётся из
//! снимка настроек и разбирается один раз на поколение настроек (Store::generation) — на пути тика нет разбора строк.
//! Порядок чтения: сначала поколение, потом значение — значение новее поколения приведёт к повторному разбору на
//! следующем чтении, но никогда к старому числу при новом поколении. Тикер — ТОЛЬКО тикер присутствия биржи
//! (TickerIndex::venue_ticker, правка критика П1): без присутствия числа нет (не показное имя монеты).
//! Кто вызывает: core/settlement_unit.rs (route, ratio — порядок API → владелец → 1), core/ticker_unit.rs (признак),
//! core/ticker_unit_view.rs (показ), core/ticker_units_typo.rs (опечатки) — решение 622.
//! От чего зависит: settings/ticker_units.rs (разбор), settings (Store::generation, get_exact), core/ticker_index.rs.
//! Настройки: venue.ticker_units.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use rust_decimal::Decimal;

use crate::core::types::{Asset, VenueId};
use crate::settings::scope::Scope;
use crate::settings::ticker_units::{NAME, parse};

use super::engine::{Core, rd, wr};

/// Разобранные числа по бирже: (поколение настроек, тикер → per_raw).
type Parsed = (u64, Arc<HashMap<String, Decimal>>);

/// Кеш разобранных значений настройки по биржам. Единственный писатель — `numbers`.
#[derive(Default)]
pub struct Cache {
    by_venue: RwLock<HashMap<VenueId, Parsed>>,
}

/// Что делает: числа владельца биржи v (тикер в верхнем регистре → per_raw = 1/ЧИСЛО). Принимает: ядро, биржу.
/// Возвращает: карту (пусто — не задана или значение не разбирается: проверка при записи этого не пускает, ручная
/// правка базы — значение целиком не применяется). Ошибок нет.
pub(super) fn numbers(core: &Core, v: &VenueId) -> Arc<HashMap<String, Decimal>> {
    let settings = &core.inner.deps.settings;
    let generation = settings.generation();
    let cache = &core.inner.units561.owner;
    if let Some((g, map)) = rd(&cache.by_venue).get(v)
        && *g == generation
    {
        return map.clone();
    }
    let map = Arc::new(
        settings
            .get_exact(NAME, &Scope::Venue(v.0.clone()))
            .and_then(|value| parse(&value).ok())
            .unwrap_or_default(),
    );
    wr(&cache.by_venue).insert(v.clone(), (generation, map.clone()));
    map
}

/// Что делает: тикер присутствия монеты на бирже (без отката на показное имя — правка П1). Принимает: ядро, биржу,
/// монету. Возвращает: тикер биржи; None — присутствия нет. Ошибок нет.
pub(super) fn venue_ticker(core: &Core, v: &VenueId, asset: &Asset) -> Option<String> {
    rd(&core.inner.tickers)
        .venue_ticker
        .get(&(v.clone(), asset.clone()))
        .map(|(t, _)| t.clone())
}

/// Что делает: per_raw владельца для монеты на бирже v. Принимает: ядро, биржу, монету.
/// Возвращает: Some(per_raw) — строка тикера присутствия есть в venue.ticker_units этой биржи; None — DEX (настройки
/// у DEX нет), присутствия нет, строки нет. Только память. Ошибок нет.
pub(super) fn of(core: &Core, v: &VenueId, asset: &Asset) -> Option<Decimal> {
    if super::trade_ops::kind(core, v).ok()? == crate::gateway::contract::VenueKind::Dex {
        return None;
    }
    let ticker = venue_ticker(core, v, asset)?;
    numbers(core, v).get(&ticker.to_uppercase()).copied()
}
