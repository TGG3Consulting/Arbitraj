//! Файл: core/cash_rate.rs
//! Что делает: решение 770 (С11) — память коэффициентов K: цена одной единицы валюты в USDT, у каждой биржи своя. Пишет только
//! cash_rate_job.rs (стакан пары обмена или число человека); расчёт берёт готовый снимок — без замка, базы, запроса и ожидания.
//! - now — курсы для одного расчёта; stops — почему пара во второй валюте не торгуется, пока K нет: основная валюта от него не зависит;
//! - frame, wake_all — толчки задаче K: пришёл кадр пары обмена; справочник пересобран (подписка или пары биржи изменились).
//!
//! Кто вызывает: cash_rate_job.rs; dirctx.rs (stops); tick.rs (frame); rebuild.rs (wake_all); api/quote_k.rs (all, whys).
//! От чего зависит: engine.rs, cash_unit.rs, settings/venue_quotes.rs.
//! Настройки: через venue_quotes.rs — venue.quote_asset.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use arc_swap::ArcSwap;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::core::types::{Cash, VenueId};
use crate::settings::read::At;

use super::cash_unit::Rates;
use super::engine::{Core, lk, rd, wr};

/// Коэффициент одной валюты на одной бирже.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rate {
    pub k: Decimal,
    /// Число человека: галочка «Ручной коэффициент USDC/USDT».
    pub manual: bool,
    /// Когда получен.
    pub at: DateTime<Utc>,
    /// Откуда — словами: «стакан USDC/USDT», «вручную».
    pub from: String,
    /// Прежнее значение: на экране видно, насколько K сдвинулся. None — первое.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Decimal>,
}

/// Биржа → валюта → K. Для USDT записи нет: её K всегда 1.
pub type Table = HashMap<VenueId, HashMap<String, Rate>>;

/// Память K ядра.
#[derive(Default)]
pub struct CashRates {
    now: ArcSwap<Table>,
    /// Почему K валюты не получен или не обновлён.
    whys: Mutex<BTreeMap<(String, String), String>>,
    /// Толчки задачам K бирж.
    wake: RwLock<HashMap<VenueId, Arc<Wake>>>,
    /// Сколько задач сейчас ждёт кадра. Ноль — кадр замка не берёт.
    pub(super) waiting: AtomicUsize,
}

/// Чего ждёт задача K биржи.
#[derive(Default)]
pub(super) struct Wake {
    /// Кадр пары обмена.
    pub frame: Notify,
    /// Справочник пересобран: подписка или пары биржи могли измениться.
    pub rebuilt: Notify,
}

impl CashRates {
    /// Снимок курсов. Ошибок нет.
    pub fn all(&self) -> Arc<Table> {
        self.now.load_full()
    }

    /// Ставит курсы биржи целиком; пусто — у биржи нет списка валют. Ошибок нет.
    pub(super) fn put(&self, venue: &VenueId, rates: HashMap<String, Rate>) {
        self.now.rcu(|old| {
            let mut all = Table::clone(old);
            if rates.is_empty() {
                all.remove(venue);
            } else {
                all.insert(venue.clone(), rates.clone());
            }
            all
        });
    }

    /// Причины, по которым K нет или он прежний: (биржа, валюта) → текст. Ошибок нет.
    pub fn whys(&self) -> BTreeMap<(String, String), String> {
        lk(&self.whys).clone()
    }

    /// Ставит или снимает причину. Ошибок нет.
    pub(super) fn why(&self, venue: &VenueId, cur: &str, text: Option<String>) {
        let key = (venue.0.clone(), cur.to_string());
        match text {
            Some(t) => lk(&self.whys).insert(key, t),
            None => lk(&self.whys).remove(&key),
        };
    }

    /// Толчок задаче K биржи: заводится при первом обращении. Ошибок нет.
    pub(super) fn waker(&self, venue: &VenueId) -> Arc<Wake> {
        wr(&self.wake).entry(venue.clone()).or_default().clone()
    }

    /// Пришёл кадр не монеты справочника — может быть, пары обмена. Никто не ждёт — ничего не происходит. Ошибок нет.
    pub(super) fn frame(&self, venue: &VenueId) {
        if self.waiting.load(Ordering::SeqCst) == 0 {
            return;
        }
        if let Some(w) = rd(&self.wake).get(venue) {
            w.frame.notify_waiters();
        }
    }

    /// Справочник пересобран: подписка или пары биржи могли измениться. Ошибок нет.
    pub(super) fn wake_all(&self) {
        rd(&self.wake).values().for_each(|w| w.rebuilt.notify_waiters());
    }
}

/// Курсы для одного расчёта. Принимает: ядро, валюту сети. Ошибок нет.
pub fn now(core: &Core, d: &str) -> Rates {
    Rates::new(d, core.inner.cash_rates.all())
}

/// Почему пара не торгуется без K: цену в её валюте не перевести в валюту сети. None — торгуется: K есть или не нужен (валюта пары и есть
/// валюта сети). Принимает: ядро, биржу, тикер монеты, валюту пары, валюту сети. Только память. Ошибок нет.
pub fn stops(core: &Core, venue: &VenueId, ticker: &str, cash: &Cash, d: &str) -> Option<String> {
    let at = At { venue: Some(&venue.0), coin: None };
    let cur = crate::settings::venue_quotes::name(&core.inner.deps.settings, at, cash).ok()?;
    let no = now(core, d).ratio(venue, &cur).err()?;
    Some(format!("{no}: {ticker}/{cur} не пересчитать в валюту сети"))
}
