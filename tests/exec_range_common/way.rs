//! Файл: tests/exec_range_common/way.rs
//! Что делает: проверка механизма, не запись — что происходит на площадках стенда решения 683 и между ними: чем кончаются продажи,
//! какие выводы запрошены, чего у цели нет, ловушки теста.
//! Кто вызывает: tests/exec_range_common/{lane,mod}.rs и тесты. От чего зависит: tests/deod_661_common/shop.rs.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use rust_decimal::Decimal;

use crate::deod_661_common::shop::{Bids, Shop};

/// Чем кончается каждая продажа на площадке.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// Снята диапазоном исполнения.
    Range,
    /// Снята с нулём по другой причине.
    Plain,
    /// Обмен откатился в блоке (DEX).
    Reverted,
}

pub type Hook = Box<dyn FnOnce() + Send>;

/// Что происходит на площадках и между ними.
#[derive(Default)]
pub struct Way {
    pub cuts: Mutex<HashMap<&'static str, Cut>>,
    /// Запрошенные выводы: откуда, сколько.
    pub sent: Mutex<Vec<(&'static str, Decimal)>>,
    /// Что уезжало каждым из них: тикер.
    pub what: Mutex<Vec<String>>,
    /// Площадка вывод отклоняет.
    pub refuse: Mutex<bool>,
    /// Сколько раз адреса депозита не будет: перегон срывается до запроса вывода.
    pub no_address: Mutex<usize>,
    /// Стакан площадки, который придёт после первого зачисления.
    pub after: Mutex<Option<(Shop, Bids)>>,
    pub landed: Mutex<Vec<usize>>,
    hooks: Mutex<HashMap<String, VecDeque<Hook>>>,
}

impl Way {
    /// Ставит ловушку на следующее событие.
    pub fn on(&self, event: &str, hook: Hook) {
        self.hooks.lock().unwrap().entry(event.to_string()).or_default().push_back(hook);
    }

    /// Исполняет очередную ловушку события, если она есть.
    pub fn fire(&self, event: &str, venue: &str) {
        let hook = self.hooks.lock().unwrap().get_mut(&format!("{event} {venue}")).and_then(VecDeque::pop_front);
        if let Some(f) = hook {
            f();
        }
    }
}
