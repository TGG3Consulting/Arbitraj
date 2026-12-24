//! Файл: venues/bsc_dex/uni_runtime.rs
//! Что делает: решение 640-а — своя среда tokio («arb-universe») для службы вселенной пулов DEX ↔ DEX: проходы волн, сеансы
//! слушателей, проверки, отбор и владелец графа. Стаканы, сделки, проход кругов и касса остаются в основной среде и не ждут потоков
//! вселенной. Среда одна на процесс и живёт до его конца: остановка и подъём службы её не трогают, а процесс завершается, не дожидаясь её
//! (core/shutdown.rs — exit).
//!
//! Среду выбирает каждый подъём службы (pools/universe.rs run), и настройку можно задать после запуска бота, до подъёма:
//! - dex_dex.runtime_threads задана, среды ещё нет — создаётся с этим числом потоков; уже есть — берётся она, число на лету не меняется;
//! - не задана — подъём идёт в основной среде, как раньше; следующий прочитает настройку снова. Сеть ещё не стартовала (сеанс ждёт рынок),
//!   а число задали — служба сразу поднимается заново, уже в своей (pools/universe.rs disabled). Идущий сеанс настройка не прерывает.
//!
//! Владелец графа и построитель отбора мелких вселенной — одни на процесс и живут там, где служба поднялась первый раз; их счёт в обоих
//! случаях идёт вне рабочих потоков (spawn_blocking).
//!
//! Что у службы в своей среде своё (enter), остальное общее, как раньше:
//! - HTTP-клиент: соединения обслуживает среда, которая их открыла, — запрос сделки не должен ждать потоков вселенной;
//! - замки «одно чтение на всех» у времени блока, цены газа и сверки сети узла (apart): служба, вытесненная с таким замком, держала
//!   бы сделку. Сами значения в памяти общие; цена — иногда второй такой же запрос, в очереди служб.
//!
//! В основную среду уходят (on_main) опрос головы и прогрев газа своей вселенной (без бирж): по ним считаются круги.
//! Приоритет потоков не понижен: поток вселенной берёт короткие замки, общие со сделкой (реестр рынка, предел счёта), и вытесненный с ними
//! задержал бы её. Защита — число потоков.
//! Кто вызывает: pools/universe.rs (enter), pools/universe_pools.rs (heads, on_main), pools/{ekubo_hub, angstrom_feed}.rs (here, home).
//! От чего зависит: parts.rs, ctx.rs, node/{heads, endpoint_chain}.rs, quote/gas.rs, gateway/http_bind.rs, tokio.
//! Настройки: dex_dex.runtime_threads [вся система] — читается на каждом подъёме службы.

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use tokio::runtime::{Builder, Handle, Runtime};
use tokio::task::JoinHandle;

use crate::settings::read::At;

use super::ctx::Ctx;
use super::node::heads::Heads;
use super::parts::Parts;

/// Число потоков среды.
pub const THREADS: &str = "dex_dex.runtime_threads";

/// Среда вселенной. В static: уничтожать Runtime внутри async нельзя, а ждать её при выходе незачем.
static OWN: OnceLock<Runtime> = OnceLock::new();
/// Основная среда и её HTTP-клиент — той службы, что поднялась последней (у бота основная среда одна).
static MAIN: Mutex<Option<(Handle, reqwest::Client)>> = Mutex::new(None);

/// Среда вселенной. None — не создавалась. Ошибок нет.
pub fn handle() -> Option<Handle> {
    OWN.get().map(|r| r.handle().clone())
}

/// Идёт ли эта задача в среде вселенной. Ошибок нет.
pub fn here() -> bool {
    let now = Handle::try_current().ok().map(|h| h.id());
    now.is_some() && now == OWN.get().map(|r| r.handle().id())
}

/// Заданное число потоков. None — не задано. Ошибок нет.
pub fn wanted(ctx: &Ctx) -> Option<u64> {
    ctx.settings.integer(THREADS, At::default()).ok().filter(|n| *n > 0)
}

/// Среда и состояние для службы вселенной. Звать из основной среды. Возвращает: None — настройки нет, служба идёт в основной.
/// Ошибки (текст): среда или клиент не созданы — служба идёт в основной.
pub fn enter(p: &Parts) -> Result<Option<(Handle, Parts)>, String> {
    let Some(n) = wanted(&p.ctx) else {
        return Ok(None);
    };
    let http = crate::gateway::http_bind::builder().build().map_err(|e| format!("HTTP-клиент: {e}"))?;
    if OWN.get().is_none() {
        let threads = usize::try_from(n).map_err(|e| format!("{THREADS} = {n}: {e}"))?;
        let made = Builder::new_multi_thread().worker_threads(threads).thread_name_fn(names(threads)).enable_all().build();
        // Вторую, если её успел создать другой старт, гасим без ожидания: обычное уничтожение внутри async — паника.
        if let Err(extra) = OWN.set(made.map_err(|e| format!("потоки: {e}"))?) {
            extra.shutdown_background();
        }
    }
    let Some(own) = handle() else {
        return Ok(None);
    };
    *MAIN.lock().unwrap_or_else(|p| p.into_inner()) = Some((Handle::current(), p.ctx.http.clone()));
    let ctx = Ctx { http, chains: p.ctx.chains.apart(), ..p.ctx.clone() };
    Ok(Some((own, Parts { ctx, heads: p.heads.apart(), gas: p.gas.apart(), ..p.clone() })))
}

/// Имена потоков: рабочие среды tokio создаёт первыми, дальше — потоки счёта (граф, отбор) и записи. Ошибок нет.
fn names(workers: usize) -> impl Fn() -> String + Send + Sync + 'static {
    let made = AtomicUsize::new(0);
    move || {
        let name = if made.fetch_add(1, Ordering::Relaxed) < workers { "arb-universe" } else { "arb-uni-calc" };
        name.to_string()
    }
}

/// Голова сети для слушателей вселенной: в своей среде — со своим замком чтения. Ошибок нет.
pub fn heads(h: &Heads) -> Heads {
    if here() { h.apart() } else { h.clone() }
}

/// Основная среда: из среды вселенной — та, откуда служба вошла; иначе текущая. Звать внутри tokio. Ошибок нет.
pub fn home() -> Handle {
    parent().map_or_else(Handle::current, |(rt, _)| rt)
}

/// Задача в основной среде с её HTTP-клиентом. Принимает: окружение, работу. Возвращает: ручку задачи. Ошибок нет.
pub fn on_main<F>(ctx: &Ctx, work: impl FnOnce(Ctx) -> F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match parent() {
        Some((rt, http)) => rt.spawn(work(Ctx { http, ..ctx.clone() })),
        None => tokio::spawn(work(ctx.clone())),
    }
}

/// Основная среда и её клиент — только для задачи в среде вселенной. Ошибок нет.
fn parent() -> Option<(Handle, reqwest::Client)> {
    MAIN.lock().unwrap_or_else(|p| p.into_inner()).clone().filter(|_| here())
}
