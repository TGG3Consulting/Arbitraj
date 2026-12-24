//! Файл: venues/phemex/history_page.rs
//! Что делает: решения 562 (Р15) и 619 (К15) — страница истории одна на всех ждущих: один запрос в полёте (замок ячейки),
//! итог (записи или ошибка) годен venue.status_poll_ms от момента ОТВЕТА, событие (stale) делает страницу устаревшей сразу.
//! Ячейка — путь истории и ключ: депозиты — код монеты (deposit_page.rs), выводы — одна на все (transfers.rs). Сколько бы
//! переводов ни ждало, запрос этой ячейки — не больше одного на интервал (плюс один на событие).
//! Ограничение: ячейки общие на процесс — один адаптер Phemex на процесс (как PAUSE_UNTIL_MS в reply.rs); при двух
//! аккаунтах Phemex в одном процессе страницы смешались бы.
//! Кто вызывает: deposit_page.rs, transfers.rs.
//! От чего зависит: history.rs (fetch), reply.rs (pause_left_ms), ctx.rs, gateway/patience.rs, tokio.
//! Настройки: venue.status_poll_ms [phemex] (не задана — общей страницы нет, запрос на каждый вызов, как раньше);
//! через history.rs — venue.history_rows.
//! Официально: https://phemex-docs.github.io/#query-deposit-history-records, #query-withdraw-history-records (поиска по
//! хешу и id нет — ищем в странице), #rest-api-ratelimit-rules (группа Others — 100 запросов в минуту на пользователя).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::history;
use super::rest::Params;

/// Страница: итог запроса (записи или ошибка), момент ответа, номер события на начало запроса.
struct Page {
    at: Instant,
    mark: u64,
    rows: GatewayResult<Arc<Vec<Value>>>,
}

/// Ячейка: замок запроса со страницей и счётчик событий.
#[derive(Default)]
struct Slot {
    page: tokio::sync::Mutex<Option<Page>>,
    events: AtomicU64,
}

/// Ячейки по (путь истории, ключ).
type Slots = Mutex<HashMap<(&'static str, String), Arc<Slot>>>;
static SLOTS: LazyLock<Slots> = LazyLock::new(Default::default);

/// Что делает: ячейка (создаётся при первом обращении). Принимает: путь истории, ключ. Ошибок нет.
fn slot(path: &'static str, key: &str) -> Arc<Slot> {
    let mut m = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    m.entry((path, key.to_string())).or_default().clone()
}

/// Что делает: годится ли страница (чистая часть). Принимает: возраст от ответа, интервал venue.status_poll_ms, метку
/// страницы, счётчик событий сейчас. Возвращает: true — событий после начала её запроса не было и она моложе интервала.
/// Ошибок нет.
pub fn fresh(age: Duration, every: Duration, mark: u64, events: u64) -> bool {
    mark == events && age < every
}

/// Что делает: страница ячейки устарела (пришла монета, создан вывод). Ячейки нет — ничего. Ошибок нет.
pub fn stale(path: &'static str, key: &str) {
    let m = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(s) = m.get(&(path, key.to_string())) {
        s.events.fetch_add(1, Ordering::SeqCst);
    }
}

/// Что делает: записи истории — общие для всех ждущих ячейки. Ручная работа с «терпением» ждёт конец паузы после 429 до
/// замка, не держа других. Принимает: окружение, путь, ключ ячейки, параметры запроса (у ячейки всегда одни). Возвращает:
/// записи первой страницы. Ошибки: как history::fetch — общие для всех на интервал.
pub async fn rows(ctx: &Ctx, path: &'static str, key: &str, q: Params) -> GatewayResult<Arc<Vec<Value>>> {
    let Ok(ms) = ctx.int("venue.status_poll_ms") else {
        return history::fetch(ctx, path, q).await.map(Arc::new);
    };
    let every = Duration::from_millis(ms);
    crate::gateway::patience::wait(super::reply::pause_left_ms()).await;
    let s = slot(path, key);
    let mut page = s.page.lock().await;
    let events = s.events.load(Ordering::SeqCst);
    if let Some(p) = page.as_ref()
        && fresh(p.at.elapsed(), every, p.mark, events)
    {
        return p.rows.clone();
    }
    let rows = history::fetch(ctx, path, q).await.map(Arc::new);
    // Момент страницы — момент ответа (правка 1 критика v1): очередь замка читает её, а не шлёт по запросу каждый.
    *page = Some(Page {
        at: Instant::now(),
        mark: events,
        rows: rows.clone(),
    });
    rows
}
