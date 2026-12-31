//! Файл: gateway/by_pair.rs
//! Что делает: решение 770 — карта адаптера биржи по паре «тикер монеты, валюта пары»: справочник пар, стаканы, привязка пар к
//! сессии. У монеты может быть две пары (X/USDT и X/USDC): по одному тикеру вторая затёрла бы первую. Поиск — без копии тикера;
//! валют у монеты единицы, поэтому внутри — короткий список. Skipped — журнал о парах, которые справочник пропустил; missing_main —
//! о монетах подписки без пары.
//! Кто вызывает: у всех бирж, кроме CoinEx, — symbols, book, book_rest; страховки стакана bybit/backup.rs, okx/backup.rs,
//! binance/fast.rs, htx/book_mode.rs, htx/fast_resync.rs, kraken/standby.rs, phemex/book_pick.rs.
//! missing_main — market.rs тех же бирж. От чего зависит: core/types (Cash, Pair), storage/journal.rs,
//! settings/venue_quotes.rs. Настройки: venue.quote_asset (missing_main).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use crate::core::types::{Cash, Pair};
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::settings::venue_quotes;
use crate::storage::journal::{Journal, Level};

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

/// Монеты подписки без торгуемой пары (имена — как у `Pair`). Пара обмена между двумя деньгами подписана в обе стороны, а есть у биржи обычно
/// одна: вторая — молча, нет ни одной — предупреждение. У пары монеты к другой валюте это норма: таких пар у биржи мало — одна запись Info с
/// числом, без списка. Принимает: журнал, настройки, ID биржи, пары подписки, имена пар, которых нет. Возвращает: монеты без пары к основной
/// валюте — о них адаптер предупреждает сам, прежним текстом. Ошибок нет.
pub async fn missing_main<'a>(journal: &Journal, settings: &Store, venue: &str, pairs: &[Pair], missing: &'a [String]) -> Vec<&'a str> {
    // Списка валют нет и сделок в другой валюте нет — разбирать нечего.
    if pairs.iter().all(|p| p.cash().is_base()) {
        return missing.iter().map(String::as_str).collect();
    }
    let main = venue_quotes::base(settings, At { venue: Some(venue), coin: None }).unwrap_or_default();
    let quote = |p: &Pair| match p.cash() {
        Cash::Named(t) => t.to_string(),
        _ => main.clone(),
    };
    // Пара (что, за что) → её имя. Пара обмена — та, у которой подписана и обратная.
    let names: HashMap<(String, String), String> = pairs.iter().map(|p| ((p.ticker.clone(), quote(p)), p.to_string())).collect();
    let no: HashSet<&str> = missing.iter().map(String::as_str).collect();
    let (mut swaps, mut lost) = (HashSet::new(), vec![]);
    for ((a, b), name) in &names {
        let Some(back) = names.get(&(b.clone(), a.clone())) else { continue };
        swaps.insert(name.as_str());
        if a < b && no.contains(name.as_str()) && no.contains(back.as_str()) {
            lost.push(format!("{a} и {b}"));
        }
    }
    if !lost.is_empty() {
        lost.sort();
        let m = format!("подписка: у биржи нет пары обмена между валютами ни в одну сторону: {}", lost.join(", "));
        let _ = journal.write(Level::Warn, "venue.subscribe", Some(venue), m, None).await;
    }
    let coins = missing.iter().map(String::as_str).filter(|n| !swaps.contains(n));
    let (other, main): (Vec<&str>, Vec<&str>) = coins.partition(|n| n.contains('/'));
    if !other.is_empty() {
        let m = format!("подписка: нет торгуемой пары к другой валюте списка у {} монет", other.len());
        let _ = journal.write(Level::Info, "venue.subscribe", Some(venue), m, None).await;
    }
    main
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
