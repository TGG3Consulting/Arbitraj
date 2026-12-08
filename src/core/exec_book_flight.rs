//! Файл: core/exec_book_flight.rs
//! Что делает: решение 513 (Тигран 08.12.2026: «железобетон», бот не должен долбить биржу; живой случай MEXC 08.12 —
//! 403 WAF через 7 мин после запуска, 10 599 записей за 10 мин) — дисциплина REST-стакана пути ордера (exec_book.rs):
//! 1. single-flight на ключ (площадка, тикер площадки, сторона): параллельные вызовы ждут один запрос, после него
//!    видят снимок (кэш venue.book_stale_ms) или запомненную неудачу (exec_book_fail.rs) — свой запрос не шлют.
//!    Было (факт кода): exec_book_fail::recent проверялся до запроса, неудача записывалась только после повтора —
//!    параллельные вызовы проходили проверку и слали каждый свой GET.
//! 2. Коды без повтора: InsufficientPermissions (у MEXC/Binance — HTTP 403 WAF) и RateLimited (лимит, пауза адаптера) —
//!    повтор через exec.rest_book_retry_ms только усугубляет блок.
//! 3. Расчётная котировка (gateway/patience.rs calc_scope: сигнал, модель денежного круга, карточка) — без exec_scope и
//!    классом Background: адаптер пропускает её через свой ограничитель как фон (MEXC ip_weight.rs). Сделка и её
//!    дочерние — exec_scope, как раньше (приоритет).
//!
//! Кто вызывает: core/exec_book.rs (book_on).
//! От чего зависит: exec_book.rs (память Inner.exec_books, Key), gateway (contract, patience, urgency, errors).
//! Настройки: нет своих.

use std::future::Future;
use std::sync::Arc;

use crate::core::types::{Asset, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::frozen::QuoteSnapshot;

use super::engine::Core;
use super::exec_book::Key;

/// Замок ключа: держится, пока идёт REST этого ключа (с повтором). Принимает: ядро, ключ.
/// Возвращает: охрану замка. Ошибок нет.
pub(super) async fn enter(core: &Core, key: &Key) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
        let mut g = core
            .inner
            .exec_books
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        g.flights
            .entry(key.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    lock.lock_owned().await
}

/// Повтор запрещён для кода: WAF / нет прав и лимит. Принимает: код ошибки. Ошибок нет.
pub(super) fn no_retry(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::InsufficientPermissions | ErrorCode::RateLimited
    )
}

/// Работа площадки в нужном признаке: расчёт — класс Background без exec_scope; иначе exec_scope (путь сделки).
/// Принимает: расчёт ли, работу. Возвращает: её итог. Ошибок нет.
pub(super) async fn scoped<F: Future>(calc: bool, work: F) -> F::Output {
    if calc {
        crate::gateway::urgency::scope(crate::gateway::urgency::Urgency::Background, work).await
    } else {
        crate::gateway::patience::exec_scope(work).await
    }
}

/// Одна попытка REST-стакана. При отсутствующей локальной предпосылке HTTP не отправляется.
/// Принимает: адаптер, монету, сторону, предпосылку, расчёт ли. Возвращает: (итог, true — HTTP не отправлялся).
pub(super) async fn rest_attempt(
    x: &dyn crate::gateway::contract::Venue,
    asset: &Asset,
    side: Side,
    ready: GatewayResult<()>,
    calc: bool,
) -> (GatewayResult<QuoteSnapshot>, bool) {
    match ready {
        Ok(()) => (scoped(calc, x.quote_rest(asset, side)).await, false),
        Err(mut e) => {
            e.message = format!("REST-стакан не запрошен: {}", e.message);
            (Err(e), true)
        }
    }
}
