//! Файл: gateway/fund_book_run.rs
//! Что делает: одна обёртка внутреннего перевода биржи через книгу денег сделки (решение 518) — для ВСЕХ мест M1–M14
//! всех семи бирж (KuCoin, OKX, Bitget, Bybit, BingX, Binance, Phemex): каждый адаптер шлёт свой единственный POST
//! перевода через run_move. До POST — Moving (t0, свой ID), успех — вся сумма (OnWithdrawAcc / OnTradingAcc),
//! определённый отказ — шаг снят, «итог неизвестен» — Unknown и поиск в истории биржи в окне [t0, сейчас] не дольше
//! fund.unknown_search_s (пауза между запросами — venue.status_poll_ms, не чаще официального лимита эндпоинта; запросы
//! идут обычным REST адаптера с его ограничителями). Любая ошибка поиска (429 / 418 / 403 WAF и прочие) — стоп поиска
//! сразу и тревога fund.step_unknown, без долбёжки. POST перевода не повторяется никогда. Await базы на пути нет.
//! Кто вызывает: адаптеры venues/*/fund_move.rs.
//! От чего зависит: fund_book.rs, fund_book_guard.rs, fund_book_scope.rs, fund_book_queue.rs, fund_lookup.rs, errors.rs.
//! Настройки: fund.unknown_search_s, venue.status_poll_ms (читает адаптер и передаёт в Search).

use std::future::Future;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use super::errors::{ErrorCode, GatewayError, GatewayResult};
use super::fund_book::{self, Dest, Key, Sent, Step};
use super::fund_lookup::{Found, TransferQuery};

/// Перевод: биржа, монета, счета (названия биржи), сумма, куда, свой ID запроса (пусто — у биржи нет).
pub struct Move {
    pub venue: String,
    pub ticker: String,
    pub from: String,
    pub to: String,
    pub amount: Decimal,
    pub dest: Dest,
    pub client_id: String,
}

/// Поиск при неизвестном исходе: окно fund.unknown_search_s (с), пауза venue.status_poll_ms (мс). None — не задано:
/// поиска нет, сразу тревога.
#[derive(Debug, Clone, Copy, Default)]
pub struct Search {
    pub window_s: Option<u64>,
    pub pause_ms: Option<u64>,
}

/// Окно и пауза поиска из настроек площадки (fund.unknown_search_s, venue.status_poll_ms). Не задана — None. Ошибок нет.
pub fn search_of(s: &crate::settings::store::Store, at: crate::settings::read::At<'_>) -> Search {
    Search {
        window_s: s.integer("fund.unknown_search_s", at).ok(),
        pause_ms: s.integer("venue.status_poll_ms", at).ok(),
    }
}

/// Поиск у биржи без истории переводов по официальной документации (или до записанного ответа API): NotApplicable —
/// сразу тревога с кнопкой. Ошибка: всегда NotApplicable.
pub async fn not_applicable(_q: TransferQuery) -> GatewayResult<Found> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "поиска перевода в истории у биржи нет"))
}

fn poisoned(venue: &str, e: String) -> GatewayError {
    GatewayError::new(ErrorCode::OutcomeUnknown, Some(crate::core::types::VenueId(venue.into())), e)
}

/// Перевод через книгу. Принимает: перевод, будущее POST (итог: текст журнала, ID операции биржи), поиск в истории,
/// окно поиска. Возвращает: итог POST (или найденный в истории). Ошибки: запись занята / книга недоступна
/// (OutcomeUnknown, POST не уходил), ошибка POST; неизвестный исход, не найденный в истории, — OutcomeUnknown.
pub async fn run_move<F, L, LF>(mv: Move, send: F, lookup: L, search: Search) -> GatewayResult<(String, Option<String>)>
where
    F: Future<Output = GatewayResult<(String, Option<String>)>>,
    L: Fn(TransferQuery) -> LF,
    LF: Future<Output = GatewayResult<Found>>,
{
    let key = super::fund_book_scope::key(&mv.venue, &mv.ticker);
    let at = chrono::Utc::now().timestamp_millis();
    let sent = Sent { asked: mv.amount, client_id: mv.client_id.clone(), at, from: mv.from.clone(), to: mv.to.clone(), dest: mv.dest };
    let guard = fund_book::begin_move(&key, sent).map_err(|e| poisoned(&mv.venue, e))?;
    match send.await {
        Ok((text, op)) => {
            guard.moved(op.as_deref().unwrap_or_default()).map_err(|e| poisoned(&mv.venue, e))?;
            Ok((text, op))
        }
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            guard.unknown(&e.message).map_err(|x| poisoned(&mv.venue, x))?;
            let q = query(&mv, at);
            match settle(&key, q, &lookup, search).await {
                Some(Found::Done { op_id }) => Ok((format!("{}: перевод найден в истории биржи (операция {op_id})", e.message), Some(op_id))),
                Some(Found::Failed) => Err(GatewayError::new(ErrorCode::BadResponse, e.venue.clone(), format!("{}: в истории биржи — отказ, ничего не переведено", e.message))),
                _ => {
                    super::fund_book_queue::alert(key);
                    Err(e)
                }
            }
        }
        Err(e) => {
            guard.refused().map_err(|x| poisoned(&mv.venue, x))?;
            Err(e)
        }
    }
}

/// То же для перевода на торговый, где POST отдаёт только текст журнала (Bybit, BingX, Binance, Phemex): ID операции
/// в книгу не пишется (пусто). Принимает и ошибки: как run_move. Возвращает: текст журнала.
pub async fn run_text<F, L, LF>(mv: Move, send: F, lookup: L, search: Search) -> GatewayResult<String>
where
    F: Future<Output = GatewayResult<String>>,
    L: Fn(TransferQuery) -> LF,
    LF: Future<Output = GatewayResult<Found>>,
{
    let send = async { send.await.map(|t| (t, None)) };
    run_move(mv, send, lookup, search).await.map(|(t, _)| t)
}

/// Перевод на торговый счёт без своего ID запроса. Принимает: биржу, монету, счета, сумму. Ошибок нет.
pub fn to_trading(venue: &str, ticker: &str, (from, to): (&str, &str), amount: Decimal) -> Move {
    Move {
        venue: venue.into(),
        ticker: ticker.into(),
        from: from.into(),
        to: to.into(),
        amount,
        dest: Dest::TradingAcc,
        client_id: String::new(),
    }
}

/// Запрос поиска по шагу Moving. Принимает: перевод, t0. Ошибок нет.
fn query(mv: &Move, since_ms: i64) -> TransferQuery {
    TransferQuery {
        ticker: mv.ticker.clone(),
        from: mv.from.clone(),
        to: mv.to.clone(),
        amount: mv.amount,
        since_ms,
        until_ms: chrono::Utc::now().timestamp_millis(),
        client_id: mv.client_id.clone(),
    }
}

/// Поиск в окне [t0, сейчас] не дольше окна; найден — шаг книги подтверждён (apply). Принимает: ключ, запрос, поиск,
/// окно. Возвращает: итог (None — окно не задано или ошибка поиска: стоп сразу). Ошибок нет.
pub async fn settle<L, LF>(key: &Key, mut q: TransferQuery, lookup: &L, search: Search) -> Option<Found>
where
    L: Fn(TransferQuery) -> LF,
    LF: Future<Output = GatewayResult<Found>>,
{
    let (Some(window), Some(pause)) = (search.window_s, search.pause_ms) else {
        return None;
    };
    let started = Instant::now();
    loop {
        q.until_ms = chrono::Utc::now().timestamp_millis();
        // Любая ошибка поиска (лимит, WAF, нет истории у биржи) — стоп сразу: не долбим эндпоинт.
        let found = lookup(q.clone()).await.ok()?;
        match found {
            Found::Done { .. } | Found::Failed => {
                apply(key, &found).ok()?;
                return Some(found);
            }
            Found::Many => return Some(Found::Many),
            Found::NotFound => {}
        }
        if started.elapsed() + Duration::from_millis(pause) > Duration::from_secs(window) {
            return Some(Found::NotFound);
        }
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}

/// Подтверждает шаг Unknown{Moving} найденным итогом: Done — успех (вся сумма), Failed — отказ (шаг снят).
/// Принимает: ключ, итог. Возвращает: новый шаг (None — шаг уже не Unknown{Moving}). Ошибка: книга недоступна.
pub fn apply(key: &Key, found: &Found) -> Result<Option<Step>, String> {
    fund_book::set(key, |cur| match (cur?, found) {
        (Step::Unknown { last, .. }, Found::Done { op_id }) if matches!(**last, Step::Moving { .. }) => {
            Some(super::fund_book_guard::after_move(key, last, op_id))
        }
        (Step::Unknown { last, .. }, Found::Failed) if matches!(**last, Step::Moving { .. }) => {
            Some(super::fund_book_guard::after_refusal(last))
        }
        _ => None,
    })
}
