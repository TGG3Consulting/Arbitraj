//! Файл: gateway/by_pair.rs
//! Что делает: решение 770 — карта адаптера биржи по паре «тикер монеты, валюта пары»: справочник пар, стаканы, привязка пар к
//! сессии. У монеты может быть две пары (X/USDT и X/USDC): по одному тикеру вторая затёрла бы первую. Поиск — без копии тикера;
//! валют у монеты единицы, поэтому внутри — короткий список. Skipped — журнал о парах, которые справочник пропустил.
//! Кто вызывает: у всех бирж, кроме CoinEx, — symbols, book, book_rest; страховки стакана bybit/backup.rs, okx/backup.rs,
//! binance/fast.rs, htx/book_mode.rs, htx/fast_resync.rs, kraken/standby.rs, phemex/book_pick.rs.
//! От чего зависит: core/types (Cash). Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::core::types::Cash;

/// Значения по (тикер, валюта).
#[derive(Debug, Clone)]
pub struct ByPair<T>(HashMap<String, Vec<(Cash, T)>>);

impl<T> Default for ByPair<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

/// Справочник одной валюты: все пары — к основной (загрузка без списка валют, прогон записи).
impl<T> From<HashMap<String, T>> for ByPair<T> {
    fn from(map: HashMap<String, T>) -> Self {
        let mut all = Self::default();
        all.add(&Cash::Base, map);
        all
    }
}

impl<T> ByPair<T> {
    /// Значение пары. None — нет. Ошибок нет.
    pub fn get(&self, ticker: &str, cash: &Cash) -> Option<&T> {
        self.0.get(ticker)?.iter().find(|(c, _)| c == cash).map(|(_, v)| v)
    }

    /// Значение пары для правки. None — нет. Ошибок нет.
    pub fn get_mut(&mut self, ticker: &str, cash: &Cash) -> Option<&mut T> {
        self.0.get_mut(ticker)?.iter_mut().find(|(c, _)| c == cash).map(|(_, v)| v)
    }

    /// Значение пары; нет — ставит пустое. Тикер копируется только у новой пары (урок 13: без строки на каждый кадр). Ошибок нет.
    pub fn slot(&mut self, ticker: &str, cash: &Cash) -> &mut T
    where
        T: Default,
    {
        if self.get(ticker, cash).is_none() {
            self.insert(ticker, cash, T::default());
        }
        self.get_mut(ticker, cash).expect("вставлено выше")
    }

    /// Все значения для правки. Порядок не задан. Ошибок нет.
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.0.values_mut().flatten().map(|(_, v)| v)
    }

    /// Убирает все значения. Ошибок нет.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Кладёт значение пары вместо прежнего; другую пару монеты не трогает. Ошибок нет.
    pub fn insert(&mut self, ticker: &str, cash: &Cash, v: T) {
        let Some(all) = self.0.get_mut(ticker) else {
            self.0.insert(ticker.to_string(), vec![(cash.clone(), v)]);
            return;
        };
        match all.iter_mut().find(|(c, _)| c == cash) {
            Some(had) => had.1 = v,
            None => all.push((cash.clone(), v)),
        }
    }

    /// Добавляет пары одной валюты (тикер → значение). Ошибок нет.
    pub fn add(&mut self, cash: &Cash, map: HashMap<String, T>) {
        self.0.reserve(map.len());
        for (ticker, v) in map {
            self.insert(&ticker, cash, v);
        }
    }

    /// Убирает значение пары; другая пара монеты остаётся. Ошибок нет.
    pub fn remove(&mut self, ticker: &str, cash: &Cash) {
        if let Some(all) = self.0.get_mut(ticker) {
            all.retain(|(c, _)| c != cash);
            if all.is_empty() {
                self.0.remove(ticker);
            }
        }
    }

    /// Все пары: тикер, валюта, значение. Порядок не задан. Ошибок нет.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Cash, &T)> {
        self.0.iter().flat_map(|(t, all)| all.iter().map(move |(c, v)| (t.as_str(), c, v)))
    }

    /// Сколько пар. Ошибок нет.
    pub fn len(&self) -> usize {
        self.0.values().map(Vec::len).sum()
    }

    /// Пар нет. Ошибок нет.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Имя пары для журнала и отказа: к основной валюте — тикер монеты, как до решения 770; к другой — «X/USDC» (как у Pair). Ошибок нет.
pub fn name(ticker: &str, cash: &Cash) -> String {
    match cash {
        Cash::Named(t) => format!("{ticker}/{t}"),
        Cash::Token(x) => format!("{ticker}/{}", x.0),
        _ => ticker.to_string(),
    }
}

/// Пары справочника с неразборчивыми полями, о которых уже сказано в журнале. Дешёво клонируется.
#[derive(Debug, Clone, Default)]
pub struct Skipped(Arc<RwLock<String>>);

impl Skipped {
    /// Строка журнала, если список пропущенных пар сменился и не пуст. Принимает: «символ: причина» каждой пары. Ошибок нет.
    pub fn news(&self, pairs: &[String]) -> Option<String> {
        let text = pairs.join("; ");
        let mut told = self.0.write().unwrap_or_else(|p| p.into_inner());
        if *told == text {
            return None;
        }
        told.clone_from(&text);
        (!pairs.is_empty()).then(|| format!("symbols: пропущено пар с неразборчивыми полями: {} — {text}", pairs.len()))
    }
}
