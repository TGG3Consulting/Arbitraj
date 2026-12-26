//! Файл: core/withdraw_closed_ask.rs
//! Что делает: решение 685 — просьба человека решить самому, пока сделка ждёт открытия вывода. Команда только ставит просьбу и будит
//! ожидание: сделку ведёт её задача, она же ставит алерт (withdraw_closed_wait.rs human, relay.rs run_as). Ордер в полёте доигрывает.
//! Новой продажи и второго хозяина у сделки нет. Память процесса: после перезапуска сделка и так у человека.
//! Кто вызывает: closed_take.rs (put), withdraw_closed_wait.rs, withdraw_closed_turn.rs (take). От чего зависит: withdraw_closed.rs (waiting), engine.rs.
//! Настроек нет.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use tokio::sync::Notify;

use super::engine::{Core, lk};

/// Ядро (у тестов их несколько в процессе) и сделка.
type Key = (usize, String);

/// Кто просит и чем разбудить ожидание.
#[derive(Default)]
struct Row {
    who: Option<String>,
    bell: Arc<Notify>,
}

static ROWS: LazyLock<Mutex<HashMap<Key, Row>>> = LazyLock::new(Default::default);

/// Карта просьб; отравленный замок — как есть. Ошибок нет.
fn rows() -> MutexGuard<'static, HashMap<Key, Row>> {
    ROWS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Ключ сделки. Ошибок нет.
fn key(core: &Core, deal: &str) -> Key {
    (Arc::as_ptr(&core.inner) as usize, deal.to_string())
}

/// Убирает записи закрытых сделок ядра: просьба к проданной сделке, которую уже никто не прочитает. Ошибок нет.
fn sweep(core: &Core) {
    let ids: Vec<String> = rows().keys().filter(|k| k.0 == key(core, "").0).map(|k| k.1.clone()).collect();
    let deals = lk(&core.inner.deals);
    let gone: Vec<String> = ids.into_iter().filter(|id| !deals.get(id).is_some_and(|d| d.is_open())).collect();
    drop(deals);
    let mut all = rows();
    gone.iter().for_each(|id| drop(all.remove(&key(core, id))));
}

/// Чем разбудить ожидание сделки. Ошибок нет.
pub(super) fn bell(core: &Core, deal: &str) -> Arc<Notify> {
    sweep(core);
    rows().entry(key(core, deal)).or_default().bell.clone()
}

/// Ставит просьбу. Принимает: ядро, id сделки, кто. Возвращает: нет — сделка открытия вывода сейчас не ждёт. Ошибок нет.
pub fn put(core: &Core, deal: &str, who: &str) -> bool {
    if !lk(&core.inner.deals).get(deal).is_some_and(super::withdraw_closed::waiting) {
        return false;
    }
    let mut all = rows();
    let row = all.entry(key(core, deal)).or_default();
    row.who = Some(who.to_string());
    row.bell.notify_one();
    true
}

/// Просит ли человек. Ошибок нет.
pub(super) fn asked(core: &Core, deal: &str) -> bool {
    rows().get(&key(core, deal)).is_some_and(|r| r.who.is_some())
}

/// Забирает просьбу: кто просил. Ошибок нет.
pub(super) fn take(core: &Core, deal: &str) -> Option<String> {
    let mut all = rows();
    let k = key(core, deal);
    all.get(&k)?.who.as_ref()?;
    all.remove(&k)?.who
}

/// Ожидание кончилось: запись без просьбы не нужна. Просьба остаётся — её заберёт «Перегон»; сделка продана — запись уберёт
/// следующее ожидание (sweep). Ошибок нет.
pub(super) fn quiet(core: &Core, deal: &str) {
    let open = lk(&core.inner.deals).get(deal).is_some_and(|d| d.is_open());
    let mut all = rows();
    let k = key(core, deal);
    if !open || all.get(&k).is_some_and(|r| r.who.is_none()) {
        all.remove(&k);
    }
}
