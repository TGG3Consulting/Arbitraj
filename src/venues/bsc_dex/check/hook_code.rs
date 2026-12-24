//! Файл: venues/bsc_dex/check/hook_code.rs
//! Что делает: решение 617 (крючки) — что за код стоит за крючком пула V4 / Infinity: EXTCODEHASH крючка, реализация и
//! beacon из слотов EIP-1967 и хеш кода реализации. Снимок по (площадка, крючок) в памяти процесса; горячий путь читает его
//! без замка и без узла. Крючок-прокси — непустой слот реализации или beacon.
//! - факт пробы пула через исполнитель (check/pass_clock.rs Bound) держит этот отпечаток: в снимке другой — факт не
//!   действует, пул закрыт до новой пробы;
//! - сменился — запоминается время: влияние крючка (check/cycle.rs), измеренное раньше, не годится (quote/hook_code_gate.rs).
//!
//! Код по адресу без прокси не меняется (EIP-6780), поэтому важны слоты. Прокси со своим слотом (не EIP-1967) здесь не
//! узнаётся — его смену ловит только симуляция сделки перед отправкой.
//! Чтение с узла (read, только фоном) — check/hook_read.rs.
//! Кто вызывает: check/{hook_watch, hook_news, pass_pool, pass_clock}.rs, quote/{hook_code_gate, mod}.rs, тесты.
//! От чего зависит: check/{hook_read, state}.rs, arc-swap, tokio (watch).
//! Настройки: нет.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex};

use alloy_primitives::{Address, B256};
use arc_swap::ArcSwap;
use chrono::{DateTime, Utc};
use tokio::sync::watch;

pub use super::hook_read::read;
use super::state::Checks;

/// Отпечаток крючка.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ident {
    pub hook: Address,
    /// EXTCODEHASH крючка.
    pub code: B256,
    /// Реализация: слот EIP-1967 или implementation() beacon; 0 — не прокси (или beacon её не назвал).
    pub implementation: Address,
    /// Beacon из слота EIP-1967; 0 — нет.
    pub beacon: Address,
    /// EXTCODEHASH реализации; 0 — реализации нет.
    pub logic: B256,
}

impl Ident {
    /// Крючок — прокси EIP-1967. Ошибок нет.
    pub fn proxy(&self) -> bool {
        !self.implementation.is_zero() || !self.beacon.is_zero()
    }
}

/// Отпечаток в снимке и его последняя смена за этот запуск.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub ident: Ident,
    /// Когда бот увидел смену; None — не менялся.
    pub changed: Option<DateTime<Utc>>,
    /// Номер смены; 0 — не было.
    pub seq: u64,
    /// Пришло событие обновления, новый код ещё не прочитан.
    pub stale: bool,
    /// Последнее событие: блок, номер лога.
    pub event: (u64, u64),
}

type Snap = HashMap<(&'static str, Address), Seen>;
static SNAP: LazyLock<ArcSwap<Snap>> = LazyLock::new(|| ArcSwap::from_pointee(HashMap::new()));
/// Номер последней смены (по всем площадкам); пишется под WRITE после снимка — кто увидел номер, видит и смену.
static SEQ: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);
static WRITE: Mutex<()> = Mutex::new(());

/// Подписка на номер последней смены (check/hook_news.rs). Ошибок нет.
pub fn subscribe() -> watch::Receiver<u64> {
    SEQ.subscribe()
}

/// Крючки площадки, чей код сменился после смены номер `at`. Ошибок нет.
pub fn changed_since(venue: &'static str, at: u64) -> BTreeSet<Address> {
    SNAP.load().iter().filter(|((v, _), s)| *v == venue && s.seq > at).map(|((_, h), _)| *h).collect()
}

/// Отпечаток крючка из снимка (горячий путь, без замка). None — фон его ещё не прочитал. Ошибок нет.
pub fn get(venue: &'static str, hook: Address) -> Option<Seen> {
    SNAP.load().get(&(venue, hook)).copied()
}

/// Что нового дал прочитанный отпечаток.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Same,
    /// Крючок прочитан впервые за этот запуск.
    First,
    /// Сменился (прежний отпечаток).
    Changed(Ident),
}

/// Кладёт прочитанное в снимок. Ошибок нет.
pub fn note(venue: &'static str, now: Ident) -> News {
    let _g = WRITE.lock().unwrap_or_else(|p| p.into_inner());
    let was = get(venue, now.hook);
    match was {
        Some(s) if s.ident == now && !s.stale => return News::Same,
        Some(s) => write(venue, Seen { ident: now, stale: false, ..s }),
        None => put(venue, Seen { ident: now, changed: None, seq: 0, stale: false, event: (0, 0) }),
    }
    was.map_or(News::First, |s| News::Changed(s.ident))
}

/// Событие обновления крючка: до чтения с узла его отпечаток не годен — факты проб и замеры закрыты сразу, даже если узел
/// не ответит. Принимает: площадку, крючок, место события (блок, номер лога) — то же событие второй раз (его слышат и рынок,
/// и вселенная) уже прочитанное не закрывает. Незнакомый крючок — ничего. Ошибок нет.
pub fn suspect(venue: &'static str, hook: Address, event: (u64, u64)) {
    let _g = WRITE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(s) = get(venue, hook).filter(|s| s.event < event) {
        write(venue, Seen { stale: true, event, ..s });
    }
}

/// Смена: время и следующий номер (под WRITE). Ошибок нет.
fn write(venue: &'static str, s: Seen) {
    let seq = *SEQ.borrow() + 1;
    put(venue, Seen { changed: Some(Utc::now()), seq, ..s });
    SEQ.send_replace(seq);
}

fn put(venue: &'static str, s: Seen) {
    let mut next: Snap = (**SNAP.load()).clone();
    next.insert((venue, s.ident.hook), s);
    SNAP.store(Arc::new(next));
}

impl Checks {
    /// Проверки для котировки продажи пути «биржа → DEX» — монета ещё не куплена (quote/mod.rs priced_at): с ними
    /// quote/hook_code_gate.rs не берёт крючок-прокси. Ошибок нет.
    pub fn for_path_sale(mut self, on: bool) -> Checks {
        self.path_sale = on;
        self
    }

    /// Это котировка продажи пути. Ошибок нет.
    pub fn path_sale(&self) -> bool {
        self.path_sale
    }
}
