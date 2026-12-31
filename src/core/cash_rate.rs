//! Файл: core/cash_rate.rs
//! Что делает: решение 770 (С11) — память коэффициентов K: цена одной единицы валюты в USDT, у каждой биржи своя. Пишет только
//! cash_rate_job.rs (стакан пары обмена или число человека); расчёт берёт готовый снимок — без замка, базы, запроса и ожидания.
//! - now — курсы для одного расчёта; listed, mains — основные валюты площадок (снимок сделки, deal_cash.rs); stops — почему пара во второй валюте не торгуется, пока K нет: основная валюта от него не зависит;
//! - frame, wake_all — толчки задаче K: пришёл кадр пары обмена; справочник пересобран (подписка или пары биржи изменились).
//!
//! Кто вызывает: cash_rate_job.rs; dirctx.rs (stops); tick.rs (frame); rebuild.rs (wake_all); api/quote_k.rs (all, whys).
//! От чего зависит: engine.rs, cash_unit.rs, settings/venue_quotes.rs.
//! Настройки: через venue_quotes.rs — venue.quote_asset.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use arc_swap::ArcSwap;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::core::types::{Asset, Cash, Main, Mains, Unit, VenueId};
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::cash_unit::Rates;
use super::deal::Deal;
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
    /// Почему K валюты не получен или не обновлён; решится ли это только человеком (cash_rate_job.rs refused).
    whys: Mutex<BTreeMap<(String, String), (String, bool)>>,
    /// Толчки задачам K бирж.
    wake: RwLock<HashMap<VenueId, Arc<Wake>>>,
    /// Сколько задач сейчас ждёт кадра. Ноль — кадр замка не берёт.
    pub(super) waiting: AtomicUsize,
    /// Биржи, чья последняя метка Listed — с валютами.
    marked: Mutex<HashSet<VenueId>>,
    /// Основные валюты площадок для расчётов (unit).
    names: ArcSwap<Names>,
    /// Насколько цена обмена валюты на кошельке хуже с каждой единицей объёма: (площадка DEX, отдаваемая валюта).
    slopes: Mutex<HashMap<(VenueId, String), Decimal>>,
}

/// Основные валюты площадок. Собираются заново, когда менялась настройка или набор площадок.
#[derive(Default)]
struct Names {
    /// Поколение настроек, при котором собраны; None — ещё не собирали.
    generation: Option<u64>,
    /// У какой-то биржи задан список валют.
    any: bool,
    /// Сколько площадок было: набор задаётся при запуске.
    count: usize,
    main: Arc<Mains>,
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
    /// Наклон цены обмена на кошельке, измеренный последним подбором докупки (cash_route_cost.rs on_wallet): получено за единицу = цена − наклон × объём. None — не измерен. Ошибок нет.
    pub(super) fn slope(&self, at: &VenueId, give: &str) -> Option<Decimal> {
        lk(&self.slopes).get(&(at.clone(), give.to_string())).copied()
    }

    /// Запоминает наклон; None — последний замер не вышел, прежнему числу неизвестно сколько лет: его больше нет. Ошибок нет.
    pub(super) fn sloped(&self, at: &VenueId, give: &str, slope: Option<Decimal>) {
        let key = (at.clone(), give.to_string());
        match slope {
            Some(x) => drop(lk(&self.slopes).insert(key, x)),
            None => drop(lk(&self.slopes).remove(&key)),
        }
    }

    /// Снимок курсов. Ошибок нет.
    pub fn all(&self) -> Arc<Table> {
        self.now.load_full()
    }

    /// Задан ли список валют хоть у одной биржи — по последнему проходу монеты (names). Ошибок нет.
    pub(super) fn any(&self) -> bool {
        self.names.load().any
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
        lk(&self.whys).iter().map(|(at, (text, _))| (at.clone(), text.clone())).collect()
    }

    /// Без человека K этой валюты на бирже не появится: пары у биржи нет или включён ручной ввод, а числа нет. Ошибок нет.
    pub(super) fn needs_person(&self, no: &super::cash_unit::NoRate) -> bool {
        no.net.is_some() || lk(&self.whys).get(&(no.venue.0.clone(), no.cur.clone())).is_some_and(|(_, person)| *person)
    }

    /// Ставит или снимает причину; с ней — нужен ли человек. Ошибок нет.
    pub(super) fn why(&self, venue: &VenueId, cur: &str, text: Option<(String, bool)>) {
        let key = (venue.0.clone(), cur.to_string());
        match text {
            Some(t) => lk(&self.whys).insert(key, t),
            None => lk(&self.whys).remove(&key),
        };
    }

    /// Слать ли метку Listed после подписки биржи: набор валют не пуст — да; пуст — только вслед за непустым, чтобы снять прежний. Ошибок нет.
    pub(super) fn marks(&self, venue: &VenueId, any: bool) -> bool {
        let mut marked = lk(&self.marked);
        if any { marked.insert(venue.clone()) || any } else { marked.remove(venue) }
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

/// Основные валюты площадок. None — списка валют нет ни у одной биржи и `need` не просит: расчёт идёт без K, как раньше; тогда это одно
/// сравнение поколения настроек. Ошибок нет.
fn names(core: &Core, need: bool) -> Option<Arc<Mains>> {
    let (s, all) = (&core.inner.deps.settings, &core.inner.cash_rates.names);
    // Поколение — до чтения значений: изменение посреди сборки даст новое поколение, и следующий расчёт соберёт заново.
    let generation = Some(s.generation());
    let had = all.load();
    let same = had.generation == generation;
    if same && !had.any && !need {
        return None;
    }
    if same && had.any && had.count == rd(&core.inner.kinds).len() {
        return Some(had.main.clone());
    }
    let venues: Vec<VenueId> = rd(&core.inner.kinds).iter().map(|(v, _)| v.clone()).collect();
    let any = venues.iter().any(|v| venue_quotes::is_set(s, &v.0));
    let main: Mains = if any || need {
        let main = |v: &VenueId| {
            let name = venue_quotes::base(s, At { venue: Some(&v.0), coin: None }).ok()?;
            Some(Main { name, listed: venue_quotes::is_set(s, &v.0) })
        };
        venues.iter().filter_map(|v| Some((v.clone(), main(v)?))).collect()
    } else {
        Mains::new()
    };
    let main = Arc::new(main);
    all.store(Arc::new(Names { generation, any, count: venues.len(), main: main.clone() }));
    (any || need).then_some(main)
}

/// Единица одного расчёта: валюта сети и снимок курсов. Принимает: ядро, валюту сети, есть ли в расчёте пара не к основной валюте. None —
/// списка валют нет ни у одной биржи: расчёт без K, как раньше. Ошибок нет.
pub fn unit(core: &Core, d: &str, need: bool) -> Option<Unit> {
    Some(Unit { base: names(core, need)?, rates: now(core, d) })
}

/// То же для прохода одной монеты: валюта сети — сети монеты. None — ещё и когда она не задана. Ошибок нет.
pub fn unit_of(core: &Core, asset: &Asset) -> Option<Unit> {
    let base = names(core, false)?;
    let d = super::net_cash::of_tag(core, asset.chain.as_ref()).ok()?;
    Some(Unit { base, rates: now(core, &d) })
}

/// Единица идущей сделки: курсы её входа; у биржи, которой в снимке нет, — нынешние. None — у сделки валюта одна. Ошибок нет.
pub fn unit_of_deal(core: &Core, deal: &Deal) -> Option<Unit> {
    let cash = deal.cash.as_ref()?;
    Some(Unit::of_deal(cash, mains(core), &core.inner.cash_rates.all()))
}

/// Основные валюты площадок, если список валют задан хоть у одной биржи. None — не задан: расчёт и учёт прежние. Ошибок нет.
pub(super) fn listed(core: &Core) -> Option<Arc<Mains>> {
    names(core, false)
}

/// Основные валюты площадок и без списков. Ошибок нет.
pub(super) fn mains(core: &Core) -> Arc<Mains> {
    names(core, true).unwrap_or_default()
}

/// Почему пара не торгуется без K: цену в её валюте не перевести в валюту сети. None — торгуется: K есть или не нужен (валюта пары и есть
/// валюта сети). Принимает: единицу расчёта, биржу, тикер монеты, валюту пары. Ошибок нет.
pub fn stops(unit: &Unit, venue: &VenueId, ticker: &str, cash: &Cash) -> Option<String> {
    let no = unit.ratio(venue, cash).err()?;
    let cur = unit.name(venue, cash).unwrap_or_default();
    Some(format!("{no}: {ticker}/{cur} не пересчитать в валюту сети"))
}
