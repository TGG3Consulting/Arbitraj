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

use crate::core::types::{Direction, VenueId};

use super::engine::Core;

/// Пауза биржи: с какого момента, направления.
#[derive(Debug, Clone, Default)]
struct Wait {
    since: Option<DateTime<Utc>>,
    dirs: Vec<Direction>,
}

/// Состояние: счётчик событий пополнения и паузы по биржам A.
#[derive(Default)]
struct State {
    epoch: HashMap<VenueId, u64>,
    wait: HashMap<VenueId, Wait>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

fn lock() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

/// Счётчик событий пополнения биржи — читать до ордера покупки. Принимает: биржу. Ошибок нет.
pub fn epoch(v: &VenueId) -> u64 {
    lock().epoch.get(v).copied().unwrap_or(0)
}

/// Поставить паузу направления до пополнения биржи покупки. Принимает: направление, счётчик, прочитанный до ордера,
/// сейчас. Возвращает: true — поставлена; false — после чтения счётчика пополнение уже было. Ошибок нет.
pub fn hold(d: &Direction, seen: u64, now: DateTime<Utc>) -> bool {
    let mut s = lock();
    if s.epoch.get(&d.buy_on).copied().unwrap_or(0) != seen {
        return false;
    }
    let w = s.wait.entry(d.buy_on.clone()).or_default();
    w.since.get_or_insert(now);
    if !w.dirs.contains(d) {
        w.dirs.push(d.clone());
    }
    true
}

/// Ждёт ли направление пополнения. Принимает: направление. Возвращает: (биржа, с какого момента). Ошибок нет.
pub fn waiting(d: &Direction) -> Option<(VenueId, DateTime<Utc>)> {
    let s = lock();
    let w = s.wait.get(&d.buy_on)?;
    if !w.dirs.contains(d) {
        return None;
    }
    w.since.map(|t| (d.buy_on.clone(), t))
}

/// Снять паузу биржи и сдвинуть счётчик. Принимает: биржу. Возвращает: сколько направлений ждало. Ошибок нет.
pub fn release(v: &VenueId) -> usize {
    let mut s = lock();
    *s.epoch.entry(v.clone()).or_insert(0) += 1;
    s.wait.remove(v).map_or(0, |w| w.dirs.len())
}

/// «Старт»: снять все паузы (счётчики сдвигаются). Ошибок нет.
pub fn clear() {
    let mut s = lock();
    let keys: Vec<VenueId> = s.wait.keys().cloned().collect();
    for k in keys {
        *s.epoch.entry(k).or_insert(0) += 1;
    }
    s.wait.clear();
}

/// Т2 (перенос в линию 1218, владелец 18.12): «Старт <сеть>» снимает паузы направлений этой сети. Сеть направления —
/// chain::of_dir (читает настройки и kinds) — считается ДО замка (Н11, без вложения замков): снимок list() → сеть →
/// под замком убираются совпавшие направления; у каждой биржи, с которой сняты направления, сдвигается счётчик (как
/// clear: отказ покупки, начатый до старта, паузу не поставит); биржа без направлений удаляется. Сеть направления не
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
        let Some(w) = s.wait.get_mut(&d.buy_on) else { continue };
        let before = w.dirs.len();
        w.dirs.retain(|x| x != d);
        if w.dirs.len() == before {
            continue;
        }
        n += 1;
        if w.dirs.is_empty() {
            s.wait.remove(&d.buy_on);
        }
        *s.epoch.entry(d.buy_on.clone()).or_insert(0) += 1;
    }
    n
}

/// Событие баланса: поступление котируемой монеты биржи — снять паузу (и сдвинуть счётчик, даже без паузы).
/// Принимает: биржу, тикер, изменение, котируемую монету биржи (None — не задана: ничего). Ошибок нет.
pub fn on_balance(v: &VenueId, ticker: &str, delta: rust_decimal::Decimal, quote: Option<&str>) {
    if delta > rust_decimal::Decimal::ZERO && quote == Some(ticker) {
        release(v);
    }
}

/// Все паузы для экрана: (биржа, с какого момента, направления). Ошибок нет.
pub fn list() -> Vec<(VenueId, Option<DateTime<Utc>>, Vec<Direction>)> {
    lock()
        .wait
        .iter()
        .map(|(v, w)| (v.clone(), w.since, w.dirs.clone()))
        .collect()
}
