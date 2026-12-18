//! Файл: venues/bsc_dex/node/receipts_follow_run.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд по review-2b, Б1; С-2б-3; С-2б-4 П1, П3) — задача последователя
//! вселенной (node/receipts_follow.rs): события рыночной ленты по порядку; блок — потоку разбора (receipts_idle.rs) с
//! числами настроек на этот блок; «сброс» последователя снимается строго по причине:
//! - после обрыва — когда старые «соединения» закрыты (проверка при каждом событии и раз в RECHECK);
//! - после пересинхрона — когда все «соединения» перечитали пулы (и receipts_handle.rs resynced);
//! - читатели рынка не забрали блок за dex_dex.follow_wait_max_ms (П1) — блок не разбирается: «сброс» вселенной
//!   (обрыв её «соединений» — пачки перечитают пулы), запись в журнал — одна на переход «стало / перестало» (С-2б-6
//!   П8); не задана — то же без ожидания (С-2б-5: срока «по умолчанию» нет; служба вселенной без неё и не стартует —
//!   pools/universe.rs ready);
//! - поток разбора не запустился или упал (П3) — «сброс» и запись в журнал, через dex.verify_retry_s поток
//!   пересоздаётся (накопленные за паузу блоки не разбираются: пачки всё равно перечитают пулы); не задана — задача
//!   кончается, «сброс» вселенной стоит;
//! - последователь никому не нужен (его ленту держит только эта задача) — задача кончается, рыночная лента при
//!   следующей передаче снимает связь и выключает счёт (receipts_follow.rs forward).
//!
//! Кто вызывает: node/receipts_follow.rs (follower).
//! От чего зависит: receipts.rs (Feed), receipts_idle.rs (поток, Job), receipts_hold.rs (reset, release_*), ctx.rs.
//! Настройки: cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc [система]; dex_dex.follow_wait_max_ms,
//! dex.verify_retry_s [площадка DEX] — читаются на каждый блок / сбой.

use std::sync::Arc;
use std::sync::mpsc as smpsc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::gateway::cpu_budget;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::log_rx::Unread;
use super::receipts::Feed;
use super::receipts_follow::{Ev, FOLLOW_WAIT_KEY, follow_wait_ms};
use super::receipts_idle::{self, Job};

/// Пауза пересоздания потока разбора (с).
const RETRY_KEY: &str = "dex.verify_retry_s";
/// Вид записи журнала.
const KIND: &str = "venue.ws";

/// Задача последователя (см. шапку). Принимает: ленту последователя, события рынка, окружение (настройки, журнал),
/// счёт подтверждений рынка. Ошибок нет.
pub(super) async fn run(f: Feed, mut rx: mpsc::UnboundedReceiver<Ev>, ctx: Ctx, market: Unread) {
    let ctx = &ctx;
    let mut jobs: Option<smpsc::Sender<Job>> = None;
    let (mut cut, mut late) = (false, false);
    let mut tick = tokio::time::interval(RECHECK);
    loop {
        if jobs.is_none() {
            jobs = revive(&f, ctx, &market, &mut rx).await;
            if jobs.is_none() {
                return;
            }
        }
        tokio::select! {
            ev = rx.recv() => match ev {
                None => return,
                Some(Ev::Deliver(logs, n)) => {
                    if Arc::strong_count(&f.inner) == 1 {
                        return; // ленту последователя никто не держит — он не нужен (см. шапку)
                    }
                    let mut dead = false;
                    let late_why = match follow_wait_ms(ctx) {
                        Err(e) => Some(format!("последователь вселенной: блоки не разбираются — {} — «сброс» вселенной", e.message)),
                        Ok(ms) => match parse(&f, jobs.as_ref(), logs, n, ms, ctx).await {
                            Some(true) => None,
                            Some(false) => Some(format!("последователь вселенной: читатели рынка не забирают блоки за {FOLLOW_WAIT_KEY} = {ms} мс (блок {n}) — «сброс» вселенной, пачки перечитают пулы")),
                            None => {
                                dead = true;
                                None
                            }
                        },
                    };
                    // С-2б-6 П8: «сброс» — на каждый неразобранный блок, запись в журнал — одна на переход.
                    match late_why {
                        _ if dead => {
                            jobs = None;
                            stop(&f, ctx, Level::Error, "поток разбора последователя вселенной остановился".into()).await;
                            cut = true;
                        }
                        Some(why) => {
                            f.reset(&why);
                            cut = true;
                            if !std::mem::replace(&mut late, true) {
                                ctx.log(Level::Warn, KIND, why, None).await;
                            }
                        }
                        None if std::mem::replace(&mut late, false) => {
                            let msg = format!("последователь вселенной: блоки снова разбираются (блок {n})");
                            ctx.log(Level::Info, KIND, msg, None).await;
                        }
                        None => {}
                    }
                }
                Some(Ev::Resync) => f.request_resync(),
                Some(Ev::Cut(why)) => {
                    f.reset(&why);
                    cut = true;
                }
            },
            _ = tick.tick(), if cut => {}
        }
        if cut {
            cut = !f.release_if_settled();
        } else {
            f.release_if_resynced();
        }
    }
}

/// Блок `n` потоку разбора с числами настроек на этот блок (`ms` — срок ожидания рынка). Возвращает: Some(true) —
/// разобран, Some(false) — срок ожидания рынка вышел, None — потока нет. Ошибок нет.
async fn parse(f: &Feed, jobs: Option<&smpsc::Sender<Job>>, logs: Vec<Value>, n: u64, ms: u64, ctx: &Ctx) -> Option<bool> {
    let lim = cpu_budget::limits(&ctx.settings);
    let until = Some(Instant::now() + Duration::from_millis(ms));
    let (done, wait) = oneshot::channel();
    jobs?.send(Job { f: f.clone(), logs, n, lim, until, done }).ok()?;
    wait.await.ok()
}

/// Запуск потока разбора; не вышло — «сброс», запись и повтор через dex.verify_retry_s (накопленные события
/// отбрасываются, обрыв — «сброс»). Возвращает: канал блоков; None — пауза не задана или рынок закрыл канал.
async fn revive(
    f: &Feed,
    ctx: &Ctx,
    market: &Unread,
    rx: &mut mpsc::UnboundedReceiver<Ev>,
) -> Option<smpsc::Sender<Job>> {
    loop {
        if f.idle_policy().is_some() {
            // Повторный запуск после сбоя: пауза.
            let Ok(s) = ctx.int(RETRY_KEY) else {
                let msg = format!("последователь вселенной: {RETRY_KEY} не задана — поток разбора не пересоздаётся");
                ctx.log(Level::Error, KIND, msg, None).await;
                return None;
            };
            tokio::time::sleep(Duration::from_secs(s)).await;
            loop {
                match rx.try_recv() {
                    Ok(Ev::Cut(why)) => f.reset(&why),
                    Ok(_) => {}
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => return None,
                }
            }
        }
        match receipts_idle::spawn(market.clone(), tokio::runtime::Handle::current()) {
            Ok((tx, low)) => {
                let l = low.await.ok()?;
                f.set_policy(l.policy);
                if let Some(why) = l.why {
                    let p = l.policy.unwrap_or("обычная");
                    let msg = format!("последователь вселенной: поток разбора с политикой «{p}» — {why}");
                    ctx.log(Level::Warn, KIND, msg, None).await;
                }
                return Some(tx);
            }
            Err(why) => {
                f.set_policy(None);
                stop(f, ctx, Level::Error, why).await;
            }
        }
    }
}

/// «Сброс» последователя (обрыв его «соединений» — пачки вселенной перечитают пулы) и запись в журнал. Ошибок нет.
async fn stop(f: &Feed, ctx: &Ctx, level: Level, why: String) {
    f.reset(&why);
    ctx.log(level, KIND, why, None).await;
}

/// Шаг проверки «старые соединения закрыты» после обрыва.
const RECHECK: Duration = Duration::from_millis(100);
