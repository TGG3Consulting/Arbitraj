//! Файл: core/sale_marks.rs
//! Что делает: решение 464 (t238, ревью) — отметки своих продаж для расчёта новых сделок (ride_settled.rs):
//! - ордер продажи в полёте по (площадка, монета) — от отправки ордера до его итога (credit_lock::selling: order →
//!   finish / Drop). Котировки-решения режима застрявшей монеты, перегона и «продать здесь» (ход sell_turn без ордера)
//!   сюда не попадают — они новых сделок не держат;
//! - число итогов продаж по (площадка, монета) (исполнено или исход неизвестен) — продажа, кончившаяся за время
//!   котировки новой сделки, видна по смене счётчика;
//! - сделки с неизвестным исходом продажи (Deal.sale_unsure, не закрытые и не «Беру на себя») по (площадка, монета) —
//!   набор ведётся при каждом сохранении сделки (ledger::save, ledger_load) и при итоге продажи в памяти
//!   (credit_lock::selling); новая сделка монеты на этой площадке не считается (не торгуем вслепую), человеку —
//!   уведомление deal.sale_unknown_block (одно на сделку, при входе в набор).
//!
//! Решение 770: ордера и итоги — ещё и по валюте пары: у биржи ордер в одной валюте стакан другой не меняет. Неизвестный исход держит монету целиком.
//!
//! Горячий путь: атомарные счётчики «ордеров в полёте» и «неясных» — 0: без замков; поиск по монете — по ссылке на
//! ключ (у монеты с адресом контракта без выделения памяти), площадки монеты — коротким списком.
//! Кто вызывает: credit_lock.rs (order, finish, track), ledger.rs и ledger_load.rs (track), ride_settled.rs (busy,
//! sales, unsure_of), partial.rs (busy, sales, wait).
//! От чего зависит: coin_key.rs, deal.rs, engine.rs, core/types, deps.rs (уведомление).
//! Настройки: нет (базовое поведение; уведомление — событие deal.sale_unknown_block в настройках уведомлений).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Utc};
use tokio::sync::Notify;

use crate::core::types::{Asset, Cash, VenueId};

use super::coin_key::CoinKey;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Событие уведомления: монета на площадке заблокирована — исход продажи сделки неизвестен.
pub const EVENT: &str = "deal.sale_unknown_block";

/// Метка во внутренней причине каждого отказа из-за НАШЕЙ продажи (ride_settled.rs): по ней partial.rs отличает этот
/// отказ от прочих. В текстах для человека (blocked_text, Telegram) её нет.
pub const MARK: &str = "(решение 464: своя продажа)";

/// Отметки одной пары монеты на площадке (решение 770: у биржи каждая валюта пары — свой стакан; без списка валют и на DEX пара одна).
#[derive(Debug, Default)]
struct Mark {
    /// Ордеров продажи в полёте.
    orders: u32,
    /// Итогов продаж (исполнено или исход неизвестен).
    sales: u64,
}

/// Отметки монеты: площадка и валюта пары.
type Pairs = Vec<(VenueId, Cash, Mark)>;

/// Отметки под одним замком.
#[derive(Debug, Default)]
struct Book {
    coins: HashMap<CoinKey, Pairs>,
    /// Решение 770: конец последней продажи пары на бирже, пока стакан его не показал: (площадка, монета на её счёте — одна на все сети, валюта пары). Пишется, только когда у бота
    /// есть список валют: без него пара одна, и хватает следа очереди (sell_turn.rs).
    ended: HashMap<(VenueId, CoinKey, Cash), DateTime<Utc>>,
}

/// Отметки продаж ядра (поле inner.sales).
#[derive(Debug, Default)]
pub struct Marks {
    by_coin: Mutex<Book>,
    orders_live: AtomicUsize,
    /// ID сделки → (площадка, монета) с неизвестным исходом продажи.
    unsure: Mutex<HashMap<String, (VenueId, CoinKey)>>,
    unsure_live: AtomicUsize,
    /// Будит ждущих конца ордера продажи или снятия блокировки «исход неизвестен» (partial.rs).
    pub done: Notify,
}

/// Ордер продажи в полёте; снимается finish или Drop.
pub struct Order<'a> {
    core: &'a Core,
    v: VenueId,
    key: CoinKey,
    a: &'a Asset,
    cash: Cash,
    /// Итог ордера отдан finish.
    finished: bool,
}

/// Правка отметки (площадка, монета, валюта пары) под замком. Ошибок нет.
fn edit(m: &Marks, v: &VenueId, key: &CoinKey, cash: &Cash, f: impl FnOnce(&mut Mark)) {
    edit_book(&mut lk(&m.by_coin), v, key, cash, f);
}

/// То же под уже взятым замком. Ошибок нет.
fn edit_book(g: &mut Book, v: &VenueId, key: &CoinKey, cash: &Cash, f: impl FnOnce(&mut Mark)) {
    let list = g.coins.entry(key.clone()).or_default();
    match list.iter_mut().find(|(x, c, _)| x == v && c == cash) {
        Some((.., mk)) => f(mk),
        None => {
            let mut mk = Mark::default();
            f(&mut mk);
            list.push((v.clone(), cash.clone(), mk));
        }
    }
}

/// Что делает: отметить ордер продажи в полёте. Принимает: ядро, площадку, монету. Возвращает: отметку (снять —
/// finish или Drop). Ошибок нет.
pub fn order<'a>(core: &'a Core, v: &VenueId, a: &'a Asset) -> Order<'a> {
    order_in(core, v, a, Cash::Base)
}

/// То же с валютой пары, в которой продаём (решение 770). Ошибок нет.
pub(super) fn order_in<'a>(core: &'a Core, v: &VenueId, a: &'a Asset, cash: Cash) -> Order<'a> {
    let key = CoinKey::of(a);
    let m = &core.inner.sales;
    edit(m, v, &key, &cash, |x| x.orders += 1);
    m.orders_live.fetch_add(1, Ordering::AcqRel);
    Order {
        core,
        v: v.clone(),
        key,
        a,
        cash,
        finished: false,
    }
}

impl Order<'_> {
    /// Что делает: итог ордера — исполнено или исход неизвестен — прибавляет итог продажи ДО снятия отметки «в полёте». Принимает: когда она кончилась; None — продажи не было
    /// (отказ без исполнения). Ошибок нет.
    pub fn finish(mut self, ended: Option<DateTime<Utc>>) {
        self.finished = true;
        if let Some(at) = ended {
            self.sold(at, |x| x.sales += 1);
        }
    }

    /// Правка отметки и конец продажи пары — одной правкой под одним замком. Ошибок нет.
    fn sold(&self, at: DateTime<Utc>, f: impl FnOnce(&mut Mark)) {
        let cex = || super::trade_ops::kind(self.core, &self.v) == Ok(crate::gateway::contract::VenueKind::Cex);
        let pair = (self.core.inner.cash_rates.any() && cex()).then(|| (self.v.clone(), super::coin_account::key(&self.v, self.a), self.cash.clone()));
        let mut g = lk(&self.core.inner.sales.by_coin);
        edit_book(&mut g, &self.v, &self.key, &self.cash, f);
        if let Some(key) = pair {
            let was = g.ended.entry(key).or_insert(at);
            *was = (*was).max(at);
        }
    }
}

/// ВНИМАНИЕ: отметка снимается и без finish — будущее продажи отменено (drop) или паника в задаче. Транзакция могла
/// уже уйти в сеть, итога ядро не знает: такой конец засчитывается как итог продажи (счётчик растёт) — расчёт, шедший
/// в это время, получит отказ «исполнилась, пока шла котировка», а не посчитает пул без неё.
impl Drop for Order<'_> {
    fn drop(&mut self) {
        let m = &self.core.inner.sales;
        let unknown = !self.finished;
        let dec = |x: &mut Mark| {
            x.orders = x.orders.saturating_sub(1);
            if unknown {
                x.sales += 1;
            }
        };
        if unknown {
            self.sold(Utc::now(), dec);
        } else {
            edit(m, &self.v, &self.key, &self.cash, dec);
        }
        m.orders_live.fetch_sub(1, Ordering::AcqRel);
        m.done.notify_waiters();
    }
}

/// Сумма по отметкам монеты на площадке без создания; `cash` — только этой пары (None — всех). Ошибок нет.
fn read(core: &Core, v: &VenueId, a: &Asset, cash: Option<&Cash>, f: impl Fn(&Mark) -> u64) -> u64 {
    let g = lk(&core.inner.sales.by_coin);
    let Some(list) = g.coins.get(&CoinKey::of(a)) else { return 0 };
    list.iter().filter(|(x, c, _)| x == v && cash.is_none_or(|y| super::coin_ride::same_pair(c, y))).map(|(.., mk)| f(mk)).sum()
}

/// Что делает: идёт ли сейчас ордер продажи монеты на площадке. Принимает: ядро, площадку, монету. Ошибок нет.
pub fn busy(core: &Core, v: &VenueId, a: &Asset) -> bool {
    busy_in(core, v, a, None)
}

/// То же, только в паре `cash` (None — в любой): ордер в одной валюте стакан другой не меняет (решение 770). Ошибок нет.
pub(super) fn busy_in(core: &Core, v: &VenueId, a: &Asset, cash: Option<&Cash>) -> bool {
    core.inner.sales.orders_live.load(Ordering::Acquire) != 0 && read(core, v, a, cash, |m| m.orders.into()) > 0
}

/// Что делает: число итогов продаж монеты на площадке. Принимает: ядро, площадку, монету. Ошибок нет.
pub fn sales(core: &Core, v: &VenueId, a: &Asset) -> u64 {
    sales_in(core, v, a, None)
}

/// То же, только в паре `cash` (None — во всех). Ошибок нет.
pub(super) fn sales_in(core: &Core, v: &VenueId, a: &Asset, cash: Option<&Cash>) -> u64 {
    read(core, v, a, cash, |m| m.sales)
}

/// Что делает: когда кончилась последняя продажа монеты за `cash` на бирже, которой стакан этой пары ещё не показал (решение 770). Монета — любой сети: счёт и стакан у неё одни.
/// None — такой нет. Принимает: ядро, биржу, монету, валюту пары. Ошибок нет.
pub fn ended(core: &Core, v: &VenueId, a: &Asset, cash: &Cash) -> Option<DateTime<Utc>> {
    let key = (v.clone(), super::coin_account::key(v, a), cash.clone());
    lk(&core.inner.sales.by_coin).ended.get(&key).copied()
}

/// Что делает: продажу `at` стакан показал или срок ожидания вышел — её больше не ждут. Записана новая — остаётся. Ошибок нет.
pub(super) fn shown(core: &Core, v: &VenueId, a: &Asset, cash: &Cash, at: DateTime<Utc>) {
    let key = (v.clone(), super::coin_account::key(v, a), cash.clone());
    let mut g = lk(&core.inner.sales.by_coin);
    if g.ended.get(&key) == Some(&at) {
        g.ended.remove(&key);
    }
}

/// Что делает: внести или убрать сделку в наборе «исход продажи неизвестен» по её записи; вошла впервые —
/// уведомление человеку (отдельной задачей, сделку не держит). Принимает: ядро, сделку. Ошибок нет.
pub fn track(core: &Core, d: &Deal) {
    let m = &core.inner.sales;
    let on = d.sale_unsure && !matches!(d.step, Step::Closed | Step::TakenOver);
    if !on && m.unsure_live.load(Ordering::Acquire) == 0 {
        return;
    }
    let new = {
        let mut g = lk(&m.unsure);
        let new = if on {
            let at = (d.at.clone(), CoinKey::of(d.held_asset()));
            g.insert(d.id.clone(), at).is_none()
        } else {
            // Снята — ждущие «довезти» (partial.rs) проверяют снова.
            if g.remove(&d.id).is_some() {
                m.done.notify_waiters();
            }
            false
        };
        m.unsure_live.store(g.len(), Ordering::Release);
        new
    };
    if new {
        let (core, text, v) = (core.clone(), blocked_text(d), d.at.0.clone());
        tokio::spawn(async move {
            core.inner.deps.notify(EVENT, Some(&v), &text).await;
        });
    }
}

/// Что делает: сделка с неизвестным исходом продажи монеты на площадке. Принимает: ядро, площадку, монету.
/// Возвращает: ID сделки; None — нет. Ошибок нет.
pub fn unsure_of(core: &Core, v: &VenueId, a: &Asset) -> Option<String> {
    let m = &core.inner.sales;
    if m.unsure_live.load(Ordering::Acquire) == 0 {
        return None;
    }
    let key = CoinKey::of(a);
    lk(&m.unsure)
        .iter()
        .find(|(_, (x, k))| x == v && k == &key)
        .map(|(id, _)| id.clone())
}

/// Текст блокировки монеты для человека (Telegram; на «Живом экране» и в журнале отказов — с меткой MARK, её добавляет
/// ride_settled::unsure). Ошибок нет.
pub fn blocked_text(d: &Deal) -> String {
    format!(
        "монета {} на площадке {} заблокирована: исход продажи сделки {} не известен — разберите сделку (экран \
         «Сделки» / «Ручное управление»); пока не разобрана, новые сделки этой монеты на {} не считаются",
        d.direction.asset.ticker, d.at.0, d.id, d.at.0
    )
}
