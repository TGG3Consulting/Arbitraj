//! Файл: venues/bsc_dex/pools/universe_prices.rs
//! Что делает: курсы токенов вселенной для предотбора (вынесено из universe_screen.rs, решение 620): якорь = 1, прочие —
//! от самого ликвидного подключённого пула; и счёт мелких пулов, допущенных на пару (universe_small.rs).
//! Кто вызывает: pools/{universe_screen, universe_small, universe_waves, universe_asleep, universe_fresh, universe_thin}.rs, parts_universe.rs.
//! От чего зависит: нет. Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use alloy_primitives::Address;
use rust_decimal::Decimal;

/// Пара токенов по возрастанию адреса.
pub type Pair = (Address, Address);

/// Курсы токенов вселенной: токен → (USD-монеты сети за целый токен, ликвидность пула-источника). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Prices {
    rates: Arc<RwLock<HashMap<Address, (Decimal, Decimal)>>>,
    small: Arc<Mutex<HashMap<Pair, usize>>>,
}

impl Prices {
    /// Курс токена. Ошибок нет.
    pub fn get(&self, t: &Address) -> Option<Decimal> {
        self.rates.read().unwrap_or_else(|p| p.into_inner()).get(t).map(|x| x.0)
    }

    /// Курс токена и ликвидность пула, от которого он (якорь — наибольшая). Ошибок нет.
    pub(super) fn source(&self, t: &Address) -> Option<(Decimal, Decimal)> {
        self.rates.read().unwrap_or_else(|p| p.into_inner()).get(t).copied()
    }

    /// Решение 669: курс `price` по графу вместо прежнего; якорь не меняется, пул денежнее прежнего источника научит, как
    /// раньше. `weight` — глубина, на которой курс взят: вес монеты, у которой курса не было. Ошибок нет.
    pub fn renew(&self, t: Address, (price, weight): (Decimal, Decimal)) {
        let mut g = self.rates.write().unwrap_or_else(|p| p.into_inner());
        let x = g.entry(t).or_insert((price, weight));
        if x.1 != Decimal::MAX {
            x.0 = price;
        }
    }

    /// Решение 669: отдельная копия — изменения в ней не видны здесь. Ошибок нет.
    pub(super) fn copy(&self) -> Prices {
        let rates = self.rates.read().unwrap_or_else(|p| p.into_inner()).clone();
        let small = self.small.lock().unwrap_or_else(|p| p.into_inner()).clone();
        Prices { rates: Arc::new(RwLock::new(rates)), small: Arc::new(Mutex::new(small)) }
    }

    /// Якорь — курс 1 навсегда. Ошибок нет.
    pub fn anchor(&self, t: Address) {
        self.rates.write().unwrap_or_else(|p| p.into_inner()).insert(t, (Decimal::ONE, Decimal::MAX));
    }

    /// Якоря (курс навсегда). Ошибок нет.
    pub(super) fn anchors(&self) -> Vec<Address> {
        let g = self.rates.read().unwrap_or_else(|p| p.into_inner());
        g.iter().filter(|(_, x)| x.1 == Decimal::MAX).map(|(t, _)| *t).collect()
    }

    /// Курс от пула ликвидности `liq`: берётся, если курса нет или прежний источник мельче. Ошибок нет.
    pub(super) fn learn(&self, t: Address, price: Decimal, liq: Decimal) {
        let mut g = self.rates.write().unwrap_or_else(|p| p.into_inner());
        if g.get(&t).is_none_or(|x| x.1 < liq) {
            g.insert(t, (price, liq));
        }
    }

    /// Сколько мелких пулов пары допущено этим процессом. Ошибок нет.
    pub(super) fn small(&self, p: &Pair) -> usize {
        self.small.lock().unwrap_or_else(|x| x.into_inner()).get(p).copied().unwrap_or(0)
    }

    /// Ещё один мелкий пул пары допущен. Ошибок нет.
    pub(super) fn add_small(&self, p: Pair) {
        *self.small.lock().unwrap_or_else(|x| x.into_inner()).entry(p).or_default() += 1;
    }
}
