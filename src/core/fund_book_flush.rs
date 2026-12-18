//! Файл: core/fund_book_flush.rs
//! Что делает: решение 518 — параллельный писатель книги денег сделки в базу (kind fund_book, строка на ключ: ключ, ver,
//! шаг). Путь сделки базу не ждёт: книга кладёт последний снимок ключа в очередь (gateway/fund_book_queue.rs) и будит
//! писателя. Писатель один, пишет последовательно; снимок с ver не больше записанного пропускает (опоздавший снимок не
//! перепишет новый, Done-надгробие не воскреснет). Ошибка записи — журнал Error core.fund_book и тревога (первая неудача
//! ключа), снимок возвращается в очередь; повтор через fund_book.write_retry_ms (не задана — при следующем пробуждении).
//! Старт: строки fund_book → книга (VER = максимум + 1), затем старые строки kucoin_return_funding (import_legacy) —
//! до возобновления возвратов; затем задача писателя и задача тревог (fund_book_alert.rs).
//! Кто вызывает: core/engine.rs (start — до ledger::load).
//! От чего зависит: persist.rs, usdt_return_funding.rs (import_legacy), fund_book_alert.rs, gateway/fund_book*.rs.
//! Настройки: fund_book.write_retry_ms (мс; необязательная).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::gateway::fund_book::{self, Key, Snap};
use crate::gateway::fund_book_queue as queue;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::Core;

/// Вид строк книги в core_state.
pub const KIND: &str = "fund_book";

/// Строка базы: ключ и снимок.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Row {
    pub key: Key,
    pub snap: Snap,
}

/// Загрузка книги и запуск писателя и тревог. Принимает: ядро. Ошибок нет: сбой чтения — журнал Error (книга пуста,
/// старые части идут прежним путём, как до выкладки).
pub async fn start(core: &Core) {
    let db = &core.inner.deps.db;
    let mut written = HashMap::new();
    match super::persist::load::<Row>(db, KIND).await {
        Ok(rows) => {
            for r in &rows {
                written.insert(r.key.clone(), r.snap.ver);
            }
            if let Err(e) = fund_book::load(rows.into_iter().map(|r| (r.key, r.snap)).collect()) {
                log(core, format!("книга денег сделки не загружена: {e}")).await;
            }
        }
        Err(e) => log(core, format!("книга денег сделки не прочитана из базы: {e}")).await,
    }
    if let Err(e) = super::usdt_return_funding::import_legacy(db).await {
        log(core, format!("старые записи kucoin_return_funding не прочитаны: {e}")).await;
    }
    tokio::spawn(run(core.clone(), written));
    tokio::spawn(super::fund_book_alert::run(core.clone()));
}

/// Задача писателя. Принимает: ядро, записанные ver по ключам. Ошибок нет.
async fn run(core: Core, mut written: HashMap<Key, u64>) {
    let mut failed: HashSet<Key> = HashSet::new();
    loop {
        let retry = core
            .inner
            .deps
            .settings
            .integer("fund_book.write_retry_ms", At::default())
            .ok();
        match (queue::pending(), retry) {
            (true, Some(ms)) => tokio::time::sleep(Duration::from_millis(ms)).await,
            _ => queue::wait().await,
        }
        flush(&core, &mut written, &mut failed).await;
    }
}

/// Записывает очередь. Принимает: ядро, записанные ver, ключи с неудачей. Ошибок нет: неудача — журнал, тревога,
/// снимок обратно в очередь.
pub async fn flush(core: &Core, written: &mut HashMap<Key, u64>, failed: &mut HashSet<Key>) {
    for (key, snap) in queue::take() {
        if written.get(&key).is_some_and(|w| snap.ver <= *w) {
            continue;
        }
        let row = Row { key: key.clone(), snap: snap.clone() };
        match super::persist::save(&core.inner.deps.db, KIND, &key.id(), &row).await {
            Ok(()) => {
                written.insert(key.clone(), snap.ver);
                failed.remove(&key);
            }
            Err(e) => {
                let text = format!("учёт шагов денег {} не записан в базу: {e} — повтор", key.id());
                log(core, text.clone()).await;
                if failed.insert(key.clone()) {
                    core.inner.deps.notify("fund.step_unknown", Some(&key.venue), &text).await;
                }
                queue::put_back(key, snap);
            }
        }
    }
}

async fn log(core: &Core, text: String) {
    core.inner.deps.log(Level::Error, "core.fund_book", None, text, None).await;
}
