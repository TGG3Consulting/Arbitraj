//! Файл: core/manual_own/stop_book.rs
//! Что делает: решение 621 — записи «перевод не дождались» (файл учёта, вид transfer_late): след вывода монет сделки.
//! - вывод принят — строка сразу в базу, без ожидания (stopped = нет; в память не идёт); обычный конец перевода её удаляет;
//! - человек прекратил ожидание (stop_wait.rs) — строка подтверждена базой, монеты ищет stop_late.rs;
//! - исход вывода неизвестен (stop_lost.rs) — строка сразу в поиске, но пока вывод не найден, кнопки прежние;
//! - процесс перезапущен посреди перевода — после загрузки сделок запись остаётся, если сделка остановлена в этом переводе.
//!
//! Пока запись есть: «Продать сейчас» и «Продать и перегнать» отказывают (монеты в пути), «Продано вручную» считает деньги
//! полученными на получателе и сама их не везёт — кнопка «Перегнать».
//! Кто вызывает: stop_wait.rs, stop_late.rs, stop_lost.rs, sold.rs, manual_halted.rs, manual_feed.rs, remain_others.rs, ledger_load.rs (load).
//! От чего зависит: cash_transfer/{clue, row}.rs, persist.rs, engine.rs. Замок BOOK берётся после замков сделок и WAITS.
//! Настроек нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::core::cash_transfer::clue::Clue;
use crate::core::cash_transfer::row::venue;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::persist;
use crate::core::types::VenueId;
use crate::notify::human as hu;
use crate::storage::journal::Level;

/// Вид записи в core_state.
pub const KIND: &str = "transfer_late";

/// Перевод сделки, которого перестали ждать.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Late {
    pub deal: String,
    /// Концы: «биржа» или «dex/кошелёк».
    pub from: String,
    pub to: String,
    pub clue: Clue,
    /// Ждать перестали; нет — круг ожидания жив (или умер вместе с процессом).
    pub stopped: bool,
    /// Когда ушёл вывод: старше глубины истории площадок — не ищем (clue.rs expired).
    pub at: DateTime<Utc>,
    /// Срок поиска вышел, человеку сказано: запись только держит кнопки, пока сделку не закроют.
    pub quiet: bool,
    /// Идёт запрос площадкам; последний ответ «пока нет» — в журнал только новый.
    #[serde(skip)]
    pub(super) asking: bool,
    #[serde(skip)]
    pub(super) said: String,
}

impl Late {
    pub fn new(deal: &str, (from, to): (String, String), clue: Clue, at: DateTime<Utc>) -> Self {
        Late { deal: deal.into(), from, to, clue, stopped: false, at, quiet: false, asking: false, said: String::new() }
    }
}

/// Записи по сделке (ID сделки один на всю систему).
pub(super) static BOOK: LazyLock<Mutex<HashMap<String, Late>>> = LazyLock::new(Default::default);

/// Строка в базе подтверждена. Ошибки: база не приняла.
pub async fn save(core: &Core, x: &Late) -> Result<(), String> {
    persist::save(&core.inner.deps.db, KIND, &x.deal, x).await.map_err(|e| e.to_string())
}

/// Строка в базу без ожидания: перевод не держит. Ошибок нет (сбой — в лог процесса).
pub fn save_nowait(core: &Core, x: &Late) {
    persist::save_nowait(&core.inner.deps.db, KIND, &x.deal, x);
}

/// Монеты теперь ищет круг сверки. Ошибок нет.
pub fn watch(x: Late) {
    lk(&BOOK).insert(x.deal.clone(), x);
}

/// Записи больше нет ни в памяти, ни в базе. Ошибок нет.
pub fn forget(core: &Core, deal: &str) {
    lk(&BOOK).remove(deal);
    persist::remove_nowait(&core.inner.deps.db, KIND, deal);
}

/// При запуске, после загрузки сделок. Сделка остановлена посреди этого перевода — ищем монеты. Ожидание прекратил человек —
/// и у закрытой сделки: о приходе надо сообщить. Прочее — перевод кончился, строка лишняя. Ошибок нет (сбой чтения — журнал).
pub async fn load(core: &Core) {
    let rows = match persist::load::<Late>(&core.inner.deps.db, KIND).await {
        Ok(rows) => rows,
        Err(e) => {
            let text = format!("Записи «перевод не дождались» не прочитаны: {e}");
            return core.inner.deps.log(Level::Error, "core.transfer_stop", None, text, None).await;
        }
    };
    for mut x in rows {
        let state = state(core, &x);
        if state != State::InTransit && (!x.stopped || state == State::Settled) {
            forget(core, &x.deal);
            continue;
        }
        if !x.stopped {
            x.stopped = true;
            save_nowait(core, &x);
            let text = format!("{}: перезапуск посреди перевода — бот сам ищет приход монет на {}", x.deal, x.to);
            core.inner.deps.log(Level::Warn, "core.transfer_stop", Some(&venue(&x.to).0), text, None).await;
        }
        // Решение 619: вывод из базы занят — такой же новый не примет его запись за свою.
        x.clue.own(&x.deal);
        watch(x);
    }
}

/// Что со сделкой записи.
#[derive(Debug, PartialEq)]
pub(super) enum State {
    /// Остановлена, монеты числятся в пути на получателя.
    InTransit,
    /// Остановлена, перевода за ней уже нет: приход или отказ внесён.
    Settled,
    /// Закрыта или взята человеком.
    Closed,
    /// Ещё идёт (закрытие пишется) или сделки нет в учёте.
    Other,
}

/// Состояние сделки записи сейчас. Ошибок нет.
pub(super) fn state(core: &Core, x: &Late) -> State {
    let deals = lk(&core.inner.deals);
    match deals.get(&x.deal).map(|d| (d.step, &d.transit_to)) {
        Some((Step::Halted, Some(to))) if *to == venue(&x.to) => State::InTransit,
        Some((Step::Halted, _)) => State::Settled,
        Some((Step::Closed | Step::TakenOver, _)) => State::Closed,
        _ => State::Other,
    }
}

/// Где монеты сделки ждут: получатель перевода, которого не дождались. None — записи нет или сам вывод ещё не найден
/// (stop_lost.rs): монеты могли и не уходить. Ошибок нет.
pub fn place(deal: &str) -> Option<VenueId> {
    lk(&BOOK).get(deal).filter(|x| x.clue.sent.is_some()).map(|x| venue(&x.to))
}

/// То же для сделки: монеты числятся в пути на этого получателя (приход или отказ внесён — None). Ошибок нет.
pub fn place_of(d: &Deal) -> Option<VenueId> {
    place(&d.id).filter(|to| d.transit_to.as_ref() == Some(to))
}

/// Почему бот не продаст: монеты ещё в пути или так и не нашлись. None — можно. Ошибок нет.
pub fn blocked(deal: &str) -> Option<String> {
    let to = hu::venue(&place(deal)?.0);
    if lk(&BOOK).get(deal).is_some_and(|x| x.quiet) {
        return Some(format!("монеты на {to} не пришли, бот их больше не ищет: {}", super::stop_end::BY_HAND));
    }
    Some(format!("монеты ещё в пути на {to}: придут — бот сообщит, и кнопка заработает; продали сами — «Продано вручную»"))
}
