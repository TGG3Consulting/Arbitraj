//! Файл: venues/bsc_dex/node/kept_read.rs
//! Что делает: решение 630 — чтения узла, итог которых ложится в общий кэш (decimals, цена газа, время блока, разрешение,
//! газ чаевых, книга займа, расчётная валюта, сверка сети узла), не прерываются вместе с брошенным расчётом
//! (quote/abandon.rs cancellable). Иначе при узле медленнее срока расчёта (profit.calc_timeout_ms) кэш не наполнится
//! никогда: каждый расчёт начнёт чтение заново и снова будет брошен. Чтение идёт отдельной задачей, расчёт ждёт её итог;
//! брошен расчёт — кончается только ожидание, место счёта свободно, чтение доходит до кэша.
//! Одно чтение на ключ: очередь расчётов к чтению (turn) держит само чтение, даже брошенное; следующий расчёт ждёт её и
//! берёт значение из кэша, второго запроса нет. Ждущий задачи не заводит — брошенные расчёты её не копят. Класс
//! срочности — часть ключа: чтение сделки не ждёт чтение проверок и фона. Котировка исполнения (patience::is_exec) и
//! финальная (quote_stage::is_final) в очередь не встают: чужое чтение, даже своего класса, не ждут, шлют своё.
//! Очередь — только для расчётов. Замки самих кэшей (цена газа, время блока, сверка сети, расчётная валюта), на которых
//! стоит и отправка ордера, брошенное чтение НЕ держит: они у вызывающего и уходят вместе с ним (lend — для замка,
//! который взяло само чтение). Поэтому отправка ждёт ровно то же, что до решения 630: живой вызов, а не брошенный.
//! Порядок замков у расчёта: сначала очередь, потом замок кэша, — держа замок кэша, брошенного чтения никто не ждёт.
//! Работает внутри scope: вся котировка маршрута (quote/mod.rs priced — и чтения до счёта и после него) и точка цикла.
//! Прочие пути (сборка и отправка ордера, проходы, прогрев) scope не ставят и читают на месте, как раньше. Класс, ярус
//! счёта, счётчик запросов, признак финальной и назначение котировки переходят в задачу.
//! Кто вызывает: quote/mod.rs, venue.rs, quote/abandon.rs (scope); tokens.rs (ask_decimals — tokens_decimals.rs),
//! wallet/allow_cache.rs, send/tip_gas.rs, quote/cycle_loan.rs (once); quote/{gas_fetch, cycle_cash}.rs,
//! node/{head_time, chain_seen}.rs (turn, kept, alone, lend).
//! От чего зависит: ctx.rs, gateway/{errors, urgency, calc_meter, patience, quote_purpose, quote_stage}.rs, tokio.
//! Настройки: нет.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};

use tokio::sync::OwnedMutexGuard;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::urgency::{self, Urgency};
use crate::gateway::{calc_meter, patience, quote_purpose, quote_stage};

use super::super::ctx::Ctx;

#[path = "kept_locks.rs"]
mod kept_locks;
use kept_locks::{Here, LOCKS, Locks};
pub use kept_locks::{alone, lend};

tokio::task_local! {
    /// Мы внутри работы, чьи чтения в кэш доводятся до конца. true — котировка исполнения или финальная: чужих чтений
    /// не ждёт.
    static KEEP: bool;
}

/// Ключ чтения: вид, экземпляр кэша (адрес в памяти; 0 — общий на процесс), что читается, класс срочности.
type Key = (&'static str, usize, String, Urgency);
type Lock = OwnedMutexGuard<()>;
type Flights = HashMap<Key, Arc<tokio::sync::Mutex<()>>>;

/// Очереди идущих чтений.
static FLIGHTS: LazyLock<Mutex<Flights>> = LazyLock::new(Mutex::default);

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

/// Место обычного расчёта в очереди к чтению; пустое — вне scope и у котировки исполнения.
#[derive(Default)]
pub struct Turn {
    _held: Option<Lock>,
}

/// Что делает: ждёт очередь к чтению. Принимает: вид, (экземпляр кэша, что читается). После неё кэш смотрят снова.
/// Ошибок нет.
pub async fn turn(kind: &'static str, (cache, what): (usize, String)) -> Turn {
    match mode() {
        Some(false) => {
            let one = flight((kind, cache, what, urgency::current())).lock_owned().await;
            Turn { _held: Some(one) }
        }
        _ => Turn::default(),
    }
}

/// То же без ожидания. None — чтение уже идёт (вызывающий берёт последнее известное или ждёт turn). Ошибок нет.
pub fn try_turn(kind: &'static str, (cache, what): (usize, String)) -> Option<Turn> {
    match mode() {
        Some(false) => {
            let one = flight((kind, cache, what, urgency::current())).try_lock_owned().ok()?;
            Some(Turn { _held: Some(one) })
        }
        _ => Some(Turn::default()),
    }
}

/// Что делает: чтение с записью в кэш, которое брошенный расчёт не прерывает (см. шапку); вне scope — на месте.
/// Принимает: окружение (текст ошибки), место в очереди (чтение держит его до конца), чтение со своими данными — без
/// замков кэша. Возвращает: его итог. Ошибки: ошибки чтения; Internal — задача чтения упала.
pub fn kept<T, F>(ctx: &Ctx, turn: Turn, read: F) -> impl Future<Output = GatewayResult<T>>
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
        let locks = Arc::new(Locks::default());
        let _here = Here(locks.clone());
        let read = quote_stage::final_if(quote_stage::is_final(), read);
        let read = calc_meter::scope_opt(calc_meter::current(), read);
        let read = quote_purpose::scope_opt(quote_purpose::current(), read);
        let read = urgency::inherit(LOCKS.scope(locks, read));
        let task = tokio::spawn(async move {
            let _turn = turn;
            read.await
        });
        task.await.unwrap_or_else(|e| {
            Err(ctx.err(ErrorCode::Internal, format!("чтение узла для расчёта прервано: {e}")))
        })
    }
}

/// Что делает: turn и kept разом — для кэша без своего замка. Принимает: окружение, вид, (экземпляр кэша, что читается),
/// чтение: оно само сначала смотрит кэш (пока ждали, его мог наполнить другой расчёт). Возвращает и ошибки: как kept.
pub fn once<T, F>(
    ctx: &Ctx,
    kind: &'static str,
    key: (usize, String),
    read: F,
) -> impl Future<Output = GatewayResult<T>>
where
    T: Send + 'static,
    F: Future<Output = GatewayResult<T>> + Send + 'static,
{
    let read = Box::pin(read);
    async move { kept(ctx, turn(kind, key).await, read).await }
}

/// Замок очереди по ключу; замки, которые никто не держит и не ждёт, убираются. Ошибок нет.
fn flight(key: Key) -> Arc<tokio::sync::Mutex<()>> {
    let mut all = FLIGHTS.lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, m| Arc::strong_count(m) > 1);
    all.entry(key).or_default().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Сколько очередей вида `kind` помнится. Ошибок нет.
    fn queues(kind: &str) -> usize {
        FLIGHTS.lock().unwrap().keys().filter(|k| k.0 == kind).count()
    }

    /// Ключ с номером блока: очередь прошлых блоков не копится, а занятая (чтение ещё идёт) остаётся.
    #[tokio::test]
    async fn queues_of_past_blocks_are_dropped() {
        const KIND: &str = "past_blocks_630";
        KEEP.scope(false, async {
            let hung = turn(KIND, (0, "блок 1".into())).await;
            for n in 2..100 {
                drop(turn(KIND, (0, format!("блок {n}"))).await);
            }
            assert!(queues(KIND) <= 2, "копятся: {}", queues(KIND));
            assert!(try_turn(KIND, (0, "блок 1".into())).is_none(), "занятая очередь забыта");
            drop(hung);
            drop(turn(KIND, (0, "блок 100".into())).await);
            assert_eq!(queues(KIND), 1, "отпущенные очереди остались");
        })
        .await;
    }
}
