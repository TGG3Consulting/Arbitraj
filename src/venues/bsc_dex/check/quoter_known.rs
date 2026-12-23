//! Файл: venues/bsc_dex/check/quoter_known.rs
//! Что делает: решение 581 (Г3) — отметка паузы стороны пула по сверке с квотером переживает перезапуск, чтобы та же
//! пауза не слала «ПАУЗА» заново. Отметка K — строка venue_state (storage/venue_state.rs, upsert): вид quoter_paused,
//! id `{market|universe}|{пул}|{токен входа}` (по токену входа, не Buy/Sell: у вселенной ориентация записи может
//! смениться между запусками), значение paused | resumed. Пишет её только алерт смены паузы (check/quoter_pause.rs
//! alert, один писатель на ключ: пауза — сначала сообщение, потом K; снятие — сначала K, потом сообщение).
//! load — при старте цикла сверки (check/quoter_cycle.rs run): ключи с paused своей области — в память процесса;
//! seed — пулу без итога в этом процессе (QuoterSides::none) с отметкой paused ставится флаг паузы стороны, ключ
//! снимается (посев один раз). Дальше — прежний apply (check/quoter_pause.rs): та же пауза — тишина, прошла — «снята».
//! Торговлю не меняет: сторона без итога и так не в котировке (quote/select.rs); флаг читают только quoter_one.rs и
//! quoter_pause.rs.
//! Кто вызывает: check/quoter_cycle.rs (load), check/quoter_one.rs (seed), check/quoter_pause.rs (mark).
//! От чего зависит: storage/venue_state.rs, check/quoter_memory_note.rs (source), check/quoter_sides.rs,
//! pools/depth_book.rs (label), pools/listen.rs (Pools).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use crate::core::types::{PoolRef, Side};
use crate::storage::journal::Level;
use crate::storage::venue_state;

use super::super::pools::depth_book::label;
use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::quoter_memory_note::source;
use super::quoter_sides::QuoterSides;

/// Вид строки venue_state.
pub const KIND: &str = "quoter_paused";
/// Значение: сторона на паузе.
pub const PAUSED: &str = "paused";
/// Значение: пауза снята.
pub const RESUMED: &str = "resumed";

/// Ключи с отметкой paused, ещё не посеянные: «площадка|область» → ключи.
static SEEDS: LazyLock<Mutex<HashMap<String, HashSet<String>>>> = LazyLock::new(Default::default);

/// Слот памяти процесса: площадка и область. Ошибок нет.
fn slot(p: &Pools) -> String {
    format!("{}|{}", p.ctx.place.id, source(&p.ctx))
}

/// Ключ K стороны (чистая): область, пул (у синглтона — менеджер и id), токен входа (покупка — встречный токен
/// пула, продажа — монета). Ошибок нет.
pub fn key(area: &str, e: &Entry, side: Side) -> String {
    let token_in = if side == Side::Buy { e.usdt } else { e.coin };
    let pool = match &e.pool.reference {
        PoolRef::Singleton { manager, id } => format!("{manager}/{id}"),
        r => label(r),
    };
    format!("{area}|{pool}|{token_in}")
}

/// Отметки paused своей области — в память процесса (см. шапку). Сбой базы — запись Error в журнал, посева нет
/// (повтор «ПАУЗА» после перезапуска — как до решения 581). Ошибок нет.
pub async fn load(p: &Pools) {
    let prefix = format!("{}|", source(&p.ctx));
    match venue_state::list(p.ctx.journal.db(), p.ctx.place.id, KIND, &prefix).await {
        Ok(rows) => {
            let keys = rows
                .into_iter()
                .filter(|(_, body)| body == PAUSED)
                .map(|(id, _)| id)
                .collect();
            SEEDS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(slot(p), keys);
        }
        Err(e) => {
            let msg = format!("отметки паузы сверки с квотером не прочитаны ({KIND}): {e}");
            p.ctx.log(Level::Error, "dex.quoter_pause", msg, None).await;
        }
    }
}

/// Посев флага паузы пулу без итога в этом процессе (см. шапку). Принимает: пулы, запись, сверку сторон. Ошибок нет.
pub fn seed(p: &Pools, e: &Entry, now: &mut QuoterSides) {
    if !now.none() {
        return;
    }
    let mut all = SEEDS.lock().unwrap_or_else(|x| x.into_inner());
    let Some(keys) = all.get_mut(&slot(p)) else {
        return;
    };
    for side in [Side::Buy, Side::Sell] {
        if keys.remove(&key(source(&p.ctx), e, side)) {
            now.set_paused(side, true);
        }
    }
}

/// Запись отметки K (upsert). Принимает: пулы, запись, сторону, на паузе ли. Сбой базы — Error в журнал (сторона
/// исключена в обоих случаях; последствие — повтор алерта или тишина повторной паузы после перезапуска). Ошибок нет.
pub async fn mark(p: &Pools, e: &Entry, side: Side, paused: bool) {
    let id = key(source(&p.ctx), e, side);
    let body = if paused { PAUSED } else { RESUMED };
    if let Err(err) =
        venue_state::save(p.ctx.journal.db(), p.ctx.place.id, KIND, &id, body.into()).await
    {
        let msg = format!("отметка паузы сверки с квотером {id} = {body} не записана: {err}");
        p.ctx.log(Level::Error, "dex.quoter_pause", msg, None).await;
    }
}
