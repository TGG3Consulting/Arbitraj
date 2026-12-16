//! Файл: venues/phemex/deposit_page.rs
//! Что делает: решение 562 (Р15) — страница истории депозитов монеты одна на всех, кто ждёт её зачислений: один запрос
//! в полёте (замок ячейки монеты), итог (записи или ошибка) годен venue.status_poll_ms от момента ОТВЕТА, событие
//! прихода монеты из потока аккаунта (депозит, не свой ордер) делает страницу устаревшей сразу. Сколько бы переводов
//! монеты ни ждало, запрос depositHist этой монеты — не больше одного на интервал (плюс один на событие прихода).
//! Ограничение: ячейки общие на процесс по коду монеты — один адаптер Phemex на процесс (как PAUSE_UNTIL_MS в
//! reply.rs); при двух аккаунтах Phemex в одном процессе страницы смешались бы.
//! Кто вызывает: deposits.rs (rows), user_stream_conn.rs (on_balance).
//! От чего зависит: history.rs (fetch), reply.rs (pause_left_ms), ctx.rs, gateway/patience.rs, tokio.
//! Настройки: venue.status_poll_ms [phemex] (не задана — общей страницы нет, запрос на каждый вызов, как раньше);
//! через history.rs — venue.history_rows.
//! Официально: https://phemex-docs.github.io/#query-deposit-history-records (поиска по хешу нет — ищем в странице
//! монеты), #rest-api-ratelimit-rules (группа Others — 100 запросов в минуту на пользователя).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::core::types::{BalanceChange, BalanceKind};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::history;

/// Путь истории депозитов (Query deposit history records, #query-deposit-history-records).
pub const PATH: &str = "/phemex-deposit/wallets/api/depositHist";

/// Страница монеты: итог запроса (записи или ошибка), момент ответа, номер события прихода на начало запроса.
struct Page {
    at: Instant,
    mark: u64,
    rows: GatewayResult<Arc<Vec<Value>>>,
}

/// Ячейка монеты: замок запроса со страницей и счётчик событий прихода.
#[derive(Default)]
struct Slot {
    page: tokio::sync::Mutex<Option<Page>>,
    events: AtomicU64,
}

/// Ячейки по коду монеты Phemex (как её отдаёт биржа, например «1000FLOKI»).
static SLOTS: LazyLock<Mutex<HashMap<String, Arc<Slot>>>> = LazyLock::new(Default::default);

/// Что делает: ячейка монеты (создаётся при первом обращении). Принимает: код монеты Phemex. Ошибок нет.
fn slot(currency: &str) -> Arc<Slot> {
    let mut m = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    m.entry(currency.to_string()).or_default().clone()
}

/// Что делает: годится ли страница (#query-deposit-history-records; чистая часть). Принимает: возраст от ответа,
/// интервал venue.status_poll_ms, метку страницы, счётчик событий прихода сейчас. Возвращает: true — событий после
/// начала её запроса не было и она моложе интервала. Ошибок нет.
pub fn fresh(age: Duration, every: Duration, mark: u64, events: u64) -> bool {
    mark == events && age < every
}

/// Что делает: событие баланса потока аккаунта (#subscribe-wallet-order): приход монеты не от своего ордера
/// (Deposit, не own, больше нуля — то же, что ядро принимает как приход) — её страница устарела. Ячейки нет — ничего.
/// Принимает: изменение баланса. Ошибок нет.
pub fn on_balance(c: &BalanceChange) {
    if !matches!(c.kind, BalanceKind::Deposit) || c.own || c.delta <= rust_decimal::Decimal::ZERO {
        return;
    }
    let m = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(s) = m.get(&c.asset.ticker) {
        s.events.fetch_add(1, Ordering::SeqCst);
    }
}

/// Что делает: записи истории депозитов монеты — общие для всех ждущих (#query-deposit-history-records). Ручная
/// работа с «терпением» ждёт конец паузы после 429 до замка, не держа других. Принимает: окружение, код монеты Phemex.
/// Возвращает: записи первой страницы. Ошибки: как history::fetch — общие для всех на интервал.
pub async fn rows(ctx: &Ctx, currency: &str) -> GatewayResult<Arc<Vec<Value>>> {
    let q = || vec![("currency", currency.to_string())];
    let Ok(ms) = ctx.int("venue.status_poll_ms") else {
        return history::fetch(ctx, PATH, q()).await.map(Arc::new);
    };
    let every = Duration::from_millis(ms);
    crate::gateway::patience::wait(super::reply::pause_left_ms()).await;
    let s = slot(currency);
    let mut page = s.page.lock().await;
    let events = s.events.load(Ordering::SeqCst);
    if let Some(p) = page.as_ref()
        && fresh(p.at.elapsed(), every, p.mark, events)
    {
        return p.rows.clone();
    }
    let rows = history::fetch(ctx, PATH, q()).await.map(Arc::new);
    // Момент страницы — момент ответа (правка 1 критика v1): очередь замка читает её, а не шлёт по запросу каждый.
    *page = Some(Page {
        at: Instant::now(),
        mark: events,
        rows: rows.clone(),
    });
    rows
}
