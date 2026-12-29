//! Файл: core/route_funds.rs
//! Что делает: решение 528 (живой бот 15.12: 5115 за сутки «Покупка на kucoin: После резервов счёта недостаточно
//! подтверждённых средств» — на KuCoin нет USDT, бот пытается покупать на каждом кандидате) — пауза направления до
//! пополнения: покупка отказана биржей A кодом «не хватает средств» (InsufficientBalance, решение 266 — паузы
//! signal.route_cooldown_s нет) — направление ждёт пополнения биржи A; снимается:
//! • событием баланса биржи A с поступлением (delta > 0) котируемой монеты (venue.quote_asset) — пополнение, возврат
//!   USDT, выручка своей продажи (credit_event.rs on_change);
//! • закрытием своей сделки, купленной на бирже A (ledger.rs finish);
//! • «Старт» (commands.rs set_mode_by);
//! • «Старт <сеть>» — только направления этой сети (commands.rs set_chain_by → clear_chain; Т2, владелец 18.12);
//! • кнопкой «Снять паузу» на «Живом экране» (POST /api/route_funds/release).
//! Решение 770: у биржи со списком валют пауза и счётчик — у каждой валюты свои: ключ — валюта пары покупки (Direction.buy_cash). Приход
//! валюты и закрытие сделки снимают свою, кнопка и «Старт» — все. Списка нет — валюта одна, основная: события и паузы прежние.
//! Ставится только у бирж с venue.balance_events = да (без событий снять её было бы нечем, кроме кнопки). Гонка
//! «пополнение пришло между котировкой и отказом» закрыта счётчиком событий: hold с устаревшим счётчиком не ставится.
//! Всё синхронно, свой std Mutex, без await под замком и без вложения в замок сигналов (evaluate.rs читает до него).
//! Только память: после перезапуска паузы нет (как signal.route_cooldown_s).
//! Кто вызывает: executor.rs (epoch, hold), evaluate.rs (waiting), credit_event.rs (on_balance), ledger.rs (release),
//! commands.rs («Старт» — clear, «Старт <сеть>» — clear_chain), api/route_funds.rs (кнопка).
//! От чего зависит: types (Direction, VenueId), settings (venue.balance_events, venue.quote_asset), chain.rs (of_dir — сеть
//! направления, считается до замка).
//! Настройки: venue.balance_events, venue.quote_asset (существующие).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};

use crate::core::types::{Cash, Direction, VenueId};

use super::engine::Core;

/// Пауза биржи: с какого момента, направления.
#[derive(Debug, Clone, Default)]
struct Wait {
    since: Option<DateTime<Utc>>,
    dirs: Vec<Direction>,
}

/// Одна валюта биржи: счётчик событий пополнения и пауза.
#[derive(Default)]
struct Cur {
    epoch: u64,
    wait: Option<Wait>,
}

/// Биржа A: сдвиги счётчика всех валют сразу (кнопка «Снять паузу») и её валюты.
#[derive(Default)]
struct Venue {
    whole: u64,
    cur: HashMap<Cash, Cur>,
}

impl Venue {
    fn epoch(&self, cash: &Cash) -> u64 {
        self.whole + self.cur.get(cash).map_or(0, |c| c.epoch)
    }
}

type State = HashMap<VenueId, Venue>;

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

fn lock() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

/// Счётчик событий пополнения биржи в валюте — читать до ордера покупки. Принимает: биржу, валюту пары. Ошибок нет.
pub fn epoch(v: &VenueId, cash: &Cash) -> u64 {
    lock().get(v).map_or(0, |x| x.epoch(cash))
}

/// Поставить паузу направления до пополнения биржи покупки. Принимает: направление, счётчик, прочитанный до ордера,
/// сейчас. Возвращает: true — поставлена; false — после чтения счётчика пополнение уже было. Ошибок нет.
pub fn hold(d: &Direction, seen: u64, now: DateTime<Utc>) -> bool {
    let mut s = lock();
    let v = s.entry(d.buy_on.clone()).or_default();
    if v.epoch(&d.buy_cash) != seen {
        return false;
    }
    let w = v.cur.entry(d.buy_cash.clone()).or_default().wait.get_or_insert_default();
    w.since.get_or_insert(now);
    if !w.dirs.contains(d) {
        w.dirs.push(d.clone());
    }
    true
}

/// Ждёт ли направление пополнения. Принимает: направление. Возвращает: (биржа, с какого момента). Ошибок нет.
pub fn waiting(d: &Direction) -> Option<(VenueId, DateTime<Utc>)> {
    let s = lock();
    let w = s.get(&d.buy_on)?.cur.get(&d.buy_cash)?.wait.as_ref()?;
    if !w.dirs.contains(d) {
        return None;
    }
    w.since.map(|t| (d.buy_on.clone(), t))
}

/// Снять паузы биржи во всех валютах и сдвинуть счётчик. Принимает: биржу. Возвращает: сколько направлений ждало. Ошибок нет.
pub fn release(v: &VenueId) -> usize {
    let mut s = lock();
    let v = s.entry(v.clone()).or_default();
    v.whole += 1;
    v.cur.values_mut().filter_map(|c| c.wait.take()).map(|w| w.dirs.len()).sum()
}

/// То же в одной валюте. Принимает: биржу, валюту пары. Ошибок нет.
pub fn release_cash(v: &VenueId, cash: &Cash) -> usize {
    let mut s = lock();
    let c = s.entry(v.clone()).or_default().cur.entry(cash.clone()).or_default();
    c.epoch += 1;
    c.wait.take().map_or(0, |w| w.dirs.len())
}

/// «Старт»: снять все паузы (счётчики сдвигаются). Ошибок нет.
pub fn clear() {
    for c in lock().values_mut().flat_map(|v| v.cur.values_mut()) {
        if c.wait.take().is_some() {
            c.epoch += 1;
        }
    }
}

/// Т2 (перенос в линию 1218, владелец 18.12): «Старт <сеть>» снимает паузы направлений этой сети. Сеть направления —
/// chain::of_dir (читает настройки и kinds) — считается ДО замка (Н11, без вложения замков): снимок list() → сеть →
/// под замком убираются совпавшие направления; у каждой биржи, с которой сняты направления, сдвигается счётчик (как
/// clear: отказ покупки, начатый до старта, паузу не поставит); пауза без направлений снимается. Сеть направления не
/// определилась — направление остаётся на паузе (строже). Принимает: ядро, id сети. Возвращает: сколько снято.
/// Ошибок нет.
pub fn clear_chain(core: &Core, chain: &str) -> usize {
    let mine: Vec<Direction> = list()
        .into_iter()
        .flat_map(|(_, _, dirs)| dirs)
        .filter(|d| super::chain::of_dir(core, d).is_ok_and(|c| c.0 == chain))
        .collect();
    let mut s = lock();
    let mut n = 0;
    for d in &mine {
        let Some(c) = s.get_mut(&d.buy_on).and_then(|v| v.cur.get_mut(&d.buy_cash)) else { continue };
        let Some(w) = c.wait.as_mut() else { continue };
        let before = w.dirs.len();
        w.dirs.retain(|x| x != d);
        if w.dirs.len() == before {
            continue;
        }
        n += 1;
        if w.dirs.is_empty() {
            c.wait = None;
        }
        c.epoch += 1;
    }
    n
}

/// Событие баланса: поступление валюты биржи — снять паузу этой валюты (и сдвинуть счётчик, даже без паузы).
/// Принимает: биржу, тикер, изменение, валюты биржи (settings/venue_quotes.rs list; основная — первой, списка нет — она одна; пусто — не
/// задана: ничего), основную валюту. Ошибок нет.
pub fn on_balance(v: &VenueId, ticker: &str, delta: rust_decimal::Decimal, quotes: &[String], main: &str) {
    if delta > rust_decimal::Decimal::ZERO && quotes.iter().any(|q| q == ticker) {
        release_cash(v, &crate::settings::venue_quotes::label(main, ticker));
    }
}

/// Все паузы для экрана: (биржа, с какого момента, направления). Ошибок нет.
pub fn list() -> Vec<(VenueId, Option<DateTime<Utc>>, Vec<Direction>)> {
    lock()
        .iter()
        .flat_map(|(v, x)| x.cur.values().filter_map(move |c| c.wait.as_ref().map(|w| (v.clone(), w.since, w.dirs.clone()))))
        .collect()
}
