//! Файл: venues/bsc_dex/node/kept_read.rs
//! Что делает: решение 630 — чтения узла, итог которых ложится в общий кэш (decimals, цена газа, время блока, разрешение,
//! газ чаевых, книга займа, расчётная валюта, сверка сети узла), не прерываются вместе с брошенным расчётом
//! (quote/abandon.rs cancellable). Иначе при узле медленнее срока расчёта (profit.calc_timeout_ms) кэш не наполнится
//! никогда: каждый расчёт начнёт чтение заново и снова будет брошен. Чтение идёт отдельной задачей, расчёт ждёт её итог;
//! брошен расчёт — кончается только ожидание, место счёта свободно, чтение доходит до кэша.
//! Одно чтение на ключ: у кэшей со своим замком (kept) задача держит этот замок до конца; у кэшей без замка (once) —
//! замок ключа здесь. Следующий расчёт ждёт замок и берёт значение из кэша, второго запроса нет. Ждущий задачи не
//! заводит — брошенные расчёты её не копят. Класс срочности — часть ключа once: чтение сделки не ждёт чтение проверок и
//! фона. Котировка исполнения (patience::is_exec) и финальная (quote_stage::is_final) замок ключа не берёт вовсе: чужое
//! чтение, даже своего класса, не ждёт, а шлёт своё — как до решения 630, запросов не прибавляется.
//! Работает внутри scope: вся котировка маршрута (quote/mod.rs priced — и чтения до счёта и после него) и точка цикла.
//! Прочие пути (сборка и отправка ордера, проходы, прогрев) scope не ставят и читают на месте, как раньше. Класс, ярус
//! счёта, счётчик запросов, признак финальной и назначение котировки переходят в задачу.
//! Кто вызывает: quote/mod.rs, venue.rs, quote/abandon.rs (scope); tokens.rs (ask_decimals — tokens_decimals.rs), wallet/allow_cache.rs, send/tip_gas.rs, quote/cycle_loan.rs (once);
//! quote/gas_fetch.rs, quote/cycle_cash.rs, node/{head_time, chain_seen}.rs (kept).
//! От чего зависит: ctx.rs, gateway/{errors, urgency, calc_meter, patience, quote_purpose, quote_stage}.rs, tokio.
//! Настройки: нет.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::urgency::{self, Urgency};
use crate::gateway::{calc_meter, patience, quote_purpose, quote_stage};

use super::super::ctx::Ctx;

tokio::task_local! {
    /// Мы внутри работы, чьи чтения в кэш доводятся до конца. true — котировка исполнения или финальная: чужих чтений
    /// не ждёт.
    static KEEP: bool;
}

/// Ключ чтения: вид, экземпляр кэша (адрес в памяти; 0 — общий на процесс), что читается, класс срочности.
type Key = (&'static str, usize, String, Urgency);

/// Замки идущих чтений (once).
static FLIGHTS: LazyLock<Mutex<HashMap<Key, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Mutex::default);

/// Ставит на работу признак «чтения в кэш — отдельной задачей». Исполнение и финальная котировка узнаются в момент
/// вызова, на задаче вызывающего (в поток счёта patience::is_exec не переходит). Возвращает: её итог. Ошибок нет.
pub fn scope<F: Future>(work: F) -> impl Future<Output = F::Output> {
    let own = patience::is_exec() || quote_stage::is_final();
    KEEP.scope(own, work)
}

/// Признак работы (см. KEEP); None — вне её. Ошибок нет.
fn mode() -> Option<bool> {
    KEEP.try_with(|own| *own).ok()
}

/// Что делает: чтение с записью в кэш, которое брошенный расчёт не прерывает (см. шапку); вне scope — на месте. Принимает: окружение (текст ошибки), чтение со своими данными и замком кэша. Возвращает: его итог.
/// Ошибки: ошибки чтения; Internal — задача чтения упала.
pub fn kept<T, F>(ctx: &Ctx, read: F) -> impl Future<Output = GatewayResult<T>>
where
    T: Send + 'static,
    F: Future<Output = GatewayResult<T>> + Send + 'static,
{
    // Из кучи: будущее вызывающего не растёт на размер чтения.
    let read = Box::pin(read);
    async move {
        if mode().is_none() {
            return read.await;
        }
        let read = quote_stage::final_if(quote_stage::is_final(), read);
        let read = calc_meter::scope_opt(calc_meter::current(), read);
        let read = quote_purpose::scope_opt(quote_purpose::current(), read);
        tokio::spawn(urgency::inherit(read)).await.unwrap_or_else(|e| {
            Err(ctx.err(ErrorCode::Internal, format!("чтение узла для расчёта прервано: {e}")))
        })
    }
}

/// Что делает: kept с одним чтением на ключ — для кэша без своего замка. Принимает: окружение, вид, (экземпляр кэша, что
/// читается), чтение: оно само сначала смотрит кэш (пока ждали замок, его мог наполнить другой расчёт).
/// Возвращает: итог чтения. Ошибки: как kept.
pub fn once<T, F>(
    ctx: &Ctx,
    kind: &'static str,
    (cache, what): (usize, String),
    read: F,
) -> impl Future<Output = GatewayResult<T>>
where
    T: Send + 'static,
    F: Future<Output = GatewayResult<T>> + Send + 'static,
{
    let read = Box::pin(read);
    async move {
        let Some(own) = mode() else {
            return read.await;
        };
        if own {
            return kept(ctx, read).await;
        }
        let one = flight((kind, cache, what, urgency::current())).lock_owned().await;
        let read = async move {
            let _one = one;
            read.await
        };
        kept(ctx, read).await
    }
}

/// Замок чтения по ключу; замки, которые никто не держит и не ждёт, убираются. Ошибок нет.
fn flight(key: Key) -> Arc<tokio::sync::Mutex<()>> {
    let mut all = FLIGHTS.lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, m| Arc::strong_count(m) > 1);
    all.entry(key).or_default().clone()
}
