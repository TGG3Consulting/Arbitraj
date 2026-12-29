//! Файл: core/pass_quote.rs
//! Что делает: решение 770 (10.3 проекта) — котировки DEX одного прохода монеты: у монеты с двумя парами на бирже опорная цена и объём
//! проверки у направлений с той же биржей и DEX одни, поэтому вторая пара берёт котировку DEX первой и пулы заново не считает.
//! Память живёт один проход (evaluate_order.rs Pass) и заводится, только когда в нём есть пара не к основной валюте: у бота без списка
//! валют её нет. Пулы монеты сменились посреди прохода — котировка не отдаётся, считается новая.
//! Только сигнал: расчёт кандидата, решение и ордер берут свою свежую котировку.
//! Кто вызывает: evaluate.rs (заводит), side_quote.rs (берёт и кладёт). От чего зависит: engine.rs, quote_cache.rs (поколение пулов).
//! Настройки: нет.

use std::sync::Mutex;

use rust_decimal::Decimal;

use crate::core::types::{Direction, Quote, Side, Unit, VenueId};

use super::engine::{Core, lk};

/// Что общего у направлений одного прохода монеты: курсы и котировки DEX. Пусто — валюта одна.
#[derive(Debug, Clone, Copy, Default)]
pub struct Round<'a> {
    pub unit: Option<&'a Unit>,
    pub quotes: Option<&'a PassQuotes>,
}

/// Котировка стороны DEX: площадки направления, сторона, объём, поколение пулов до котировки.
#[derive(Debug)]
struct Row {
    way: (VenueId, VenueId),
    side: Side,
    qty: Decimal,
    generation: Option<u64>,
    quote: Quote,
}

/// Память прохода.
#[derive(Debug, Default)]
pub struct PassQuotes(Mutex<Vec<Row>>);

impl PassQuotes {
    /// Память нужна, когда у двух направлений прохода могут быть одни площадки: есть пара не к основной валюте. Ошибок нет.
    pub fn wanted(dirs: &[Direction]) -> Option<PassQuotes> {
        dirs.iter().any(|d| !d.buy_cash.is_base() || !d.sell_cash.is_base()).then(PassQuotes::default)
    }

    /// Готовая котировка: те же площадки, сторона и объём, пулы с тех пор не менялись. Ошибок нет.
    pub fn get(&self, core: &Core, d: &Direction, side: Side, qty: Decimal) -> Option<Quote> {
        let now = generation(core, d, side);
        let same = |r: &&Row| r.side == side && r.qty == qty && r.generation == now && r.way.0 == d.buy_on && r.way.1 == d.sell_on;
        lk(&self.0).iter().find(same).map(|r| r.quote.clone())
    }

    /// Запомнить. `generation` — снятое до котировки. Ошибок нет.
    pub fn put(&self, d: &Direction, side: Side, qty: Decimal, generation: Option<u64>, quote: Quote) {
        lk(&self.0).push(Row { way: (d.buy_on.clone(), d.sell_on.clone()), side, qty, generation, quote });
    }
}

/// Поколение пулов монеты на DEX стороны; None — у монеты нет адреса. Ошибок нет.
pub fn generation(core: &Core, d: &Direction, side: Side) -> Option<u64> {
    let venue = if side == Side::Buy { &d.buy_on } else { &d.sell_on };
    Some(lk(&core.inner.quote_cache).generation(venue, d.asset.contract?))
}
