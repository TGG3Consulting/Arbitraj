//! Файл: venues/bsc_dex/pools/universe_live.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.2, 4.1.4 проекта; Г-11, Б1 п. 2, Б4) — сеанс слушателей вселенной:
//! 1. связь с рынком (Parts.market_link, universe_link.rs): есть — общие голова и лента (лента — последователь,
//!    node/receipts_follow.rs), нет и (бирж сети по конфигурации нет (cex_configured) или Площадка — П, решение 579 Р4) —
//!    свои; нет, а биржи включены — ждёт связи или режима П; признак Universe.own (котировка циклов на вселенной —
//!    universe_link.rs cycle_quoting);
//! 2. Pools вселенной и задачи проверок (universe_pools.rs), читатель своего канала (universe_kick.rs), отбор кругов для
//!    проверок и налоги монет (universe_select.rs), новые пулы в реальном времени (universe_watch.rs);
//! 3. пулы, прошедшие предотбор раньше (SQLite uni_on), — подключаются заново без повторного предотбора;
//! 4. найденное волнами, хвостом и наблюдателем (канал found) — предотбор (universe_screen.rs) → uni_on → подключение
//!    (universe_attach.rs); пустой кусок — «проход волн окончен»: не оценённые пулы прохода оцениваются ещё раз (курсы к
//!    концу прохода известны шире); кусок, не прочитанный из-за узла, — туда же;
//! 5. связь с рынком сменилась (подписка на рынок началась, пересоздана или остановлена) — задачи сеанса и слушатели
//!    останавливаются, сеанс собирается заново на новой голове и ленте (каждый пул снова подключается из uni_on);
//! 6. этап 2в: пробуждение спящих событием добавления ликвидности (universe_wake.rs) — свой канал, читается после
//!    канала найденного (biased: новые пулы первыми); спящие — в uni_sleep, прошедшие предотбор оттуда снимаются.
//!
//! Ход — в состояние службы (UniStatus: подключено, спит, не оценено, синглтоны, общая ли голова) и журнал dex.universe.
//! Кто вызывает: pools/universe.rs.
//! От чего зависит: parts.rs, parts_universe.rs, universe_link.rs, pools/{universe_pools, universe_kick, universe_select,
//! universe_watch, universe_screen, universe_attach, universe_store, families}.rs.
//! Настройки: через вызываемые; dex.min_pool_liquidity_usd [bsc_dex] (предотбор).

use std::sync::Arc;

use alloy_primitives::Address;
use tokio::sync::{Mutex, Notify, mpsc};

use crate::storage::journal::Level;

use super::super::parts::Parts;
use super::super::parts_universe::Universe;
use super::super::universe_link::cex_configured;
use super::listen::Pools;
use super::universe::KIND;
use super::universe_attach::{self as att, Sink};
use super::universe_session::Session;
use super::universe_store::{self as store, UniPool};
use super::{families, universe_kick, universe_pools, universe_screen, universe_select, universe_wake, universe_watch};

/// Канал найденного (общий для сеансов: волны и хвост пишут, сеанс читает).
pub type Found = Arc<Mutex<mpsc::Receiver<Vec<UniPool>>>>;

/// Сеансы до отмены (см. шапку). Принимает: состояние, вселенную, толчок циклов, канал найденного (приём и отправка —
/// наблюдателю), Multicall3, размер пачки. Ошибок нет.
pub async fn run(
    p: Parts,
    u: Universe,
    kick: Arc<Notify>,
    (rx, tx): (Found, mpsc::Sender<Vec<UniPool>>),
    mc: Address,
    batch: usize,
) {
    let mut links = p.market_link.watch();
    let mut modes = p.place.watch(); // Решение 579 (Р4): режим Площадки сменился — ожидание пересматривается.
    loop {
        let link = links.borrow_and_update().clone();
        // Суд по review-2b (небл.): без связи свои голова и лента — если по конфигурации бирж сети нет; биржи включены
        // (или ядро ещё не сообщило виды) — ждём связи. Решение 579 (Р4): в П вселенная рынок не ждёт.
        if link.is_none() && !p.place.is_p() && cex_configured(&p.ctx) != Some(false) {
            u.note(|s| s.reason = Some(WAIT_MARKET.into()));
            let mut w = super::super::settings_wait::watch(&p.ctx);
            tokio::select! {
                c = links.changed() => if c.is_err() { return },
                n = w.next() => if n.is_none() { return },
                m = modes.changed() => if m.is_err() { return },
            }
            continue;
        }
        u.note(|s| s.reason = None);
        let own = link.is_none();
        let (out, events) = mpsc::channel(4096);
        let pools = universe_pools::build(&p, &u, out, link.as_ref());
        let select = Arc::new(Notify::new());
        let sink = Sink::default();
        // Суд С-8-4: задачи сеанса — в Session (гасятся при сбросе: конец сеанса и отмена службы, без сирот).
        let mut tasks = Session::new(u.clone(), sink.tasks.clone());
        tasks.extend(universe_pools::spawn(&pools, &u, own));
        tasks.push(tokio::spawn(universe_kick::run(events, u.clone(), kick.clone(), select.clone(), p.clone())));
        let sel = universe_select::run(p.clone(), u.clone(), pools.clone(), select.clone(), own);
        tasks.push(tokio::spawn(sel));
        tasks.push(tokio::spawn(universe_watch::run(pools.clone(), tx.clone())));
        // Пробуждение спящих — свой канал (review-2c Б1): читается после канала найденного; полон — ключи откладываются.
        let (wake_tx, mut wake_rx) = mpsc::channel::<Vec<UniPool>>(batch.max(1));
        let uw = u.clone();
        let woken = move |n, lost, w| uw.note(|s| (s.woken, s.wake_dropped, s.wake_waiting) = (s.woken + n, s.wake_dropped + lost, w));
        tasks.push(tokio::spawn(universe_wake::run(pools.clone(), wake_tx, (u.wake_later.clone(), PENDING_MAX, batch), woken)));
        tasks.start(own);
        u.note(|s| s.shared_head = !own);
        select.notify_one();
        let mut pending: Vec<UniPool> = again(&pools, &u, &sink).await;
        let mut inbox = rx.lock().await;
        // Конец сеанса: связь с рынком сменилась (false) или служба закрыта (true).
        let closed = loop {
            tokio::select! {
                biased;
                c = links.changed() => break c.is_err(),
                got = inbox.recv() => match got {
                    None => break true,
                    Some(list) if list.is_empty() => {
                        let retry = std::mem::take(&mut pending);
                        pending = super::universe_island::split(&pools.ctx, &u, take(&pools, &u, &sink, retry, mc, batch).await).await;
                    }
                    Some(list) => {
                        let left = take(&pools, &u, &sink, list, mc, batch).await;
                        // Предел памяти ожидающих: сверх — остаются в SQLite («не оценены», счётчик на экране).
                        let room = PENDING_MAX.saturating_sub(pending.len());
                        pending.extend(left.into_iter().take(room));
                    }
                },
                Some(list) = wake_rx.recv() => {
                    let left = take(&pools, &u, &sink, list, mc, batch).await;
                    let room = PENDING_MAX.saturating_sub(pending.len());
                    pending.extend(left.into_iter().take(room));
                }
            }
            u.note(|s| s.unpriced = pending.len());
        };
        drop(inbox);
        drop(tasks);
        if closed {
            return;
        }
    }
}

/// Причина «ждём рынок» (состояние службы, экран вселенной).
const WAIT_MARKET: &str = "вселенная DEX ↔ DEX: биржи сети включены — ждём подписку на рынок (общие голова и лента)";

/// Предел числа пулов, ждущих повторной оценки в памяти (≈ 200 байт на пул — ≈ 40 МБ).
const PENDING_MAX: usize = 200_000;

/// Пулы, прошедшие предотбор раньше, — снова к слушателям. Возвращает: пулы, которые не удалось подключить (узел).
/// Ошибок нет.
async fn again(pools: &Pools, u: &Universe, sink: &Sink) -> Vec<UniPool> {
    let mut left = Vec::new();
    for f in families::all(&pools.ctx) {
        let list = match store::on_pools(&pools.ctx, f.id).await {
            Ok(l) => l,
            Err(e) => {
                pools.ctx.log(Level::Warn, KIND, e.message, None).await;
                continue;
            }
        };
        for part in list.chunks(500) {
            if let Err(e) = att::attach(pools, u, sink, part.to_vec()).await {
                pools.ctx.log(Level::Warn, KIND, format!("вселенная DEX ↔ DEX: подключение: {}", e.message), None).await;
                left.extend_from_slice(part);
            }
        }
    }
    u.note(|s| s.attached = sink.known.lock().unwrap_or_else(|e| e.into_inner()).len());
    left
}

/// Предотбор и подключение куска. Возвращает: не оценённые и не прочитанные (повтор в конце прохода). Ошибок нет.
async fn take(pools: &Pools, u: &Universe, sink: &Sink, list: Vec<UniPool>, mc: Address, batch: usize) -> Vec<UniPool> {
    let ctx = &pools.ctx;
    let v = match universe_screen::screen(ctx, mc, batch, (&u.tokens, &u.reg), &u.prices, list.clone()).await {
        Ok(v) => v,
        Err(e) => {
            ctx.log(Level::Warn, KIND, format!("вселенная DEX ↔ DEX: предотбор: {}", e.message), None).await;
            return list;
        }
    };
    let rows: Vec<(String, String)> = v
        .on
        .iter()
        .filter_map(|(x, _)| Some((x.key(), serde_json::to_string(x).ok()?)))
        .collect();
    if let Err(e) = store::set_on(ctx, rows).await {
        ctx.log(Level::Warn, KIND, e.message, None).await;
    }
    // Этап 2в: спящие — по адресу (PoolId) для пробуждения событием добавления ликвидности (universe_wake.rs);
    // прошедшие предотбор из спящих снимаются (пары многотокенного пула делят адрес — снимаются вместе).
    let woke: Vec<String> = v.on.iter().map(|(x, _)| x.sleep_key()).collect();
    for r in [store::set_sleep(ctx, &v.sleepers).await, store::clear_sleep(ctx, woke).await] {
        if let Err(e) = r {
            ctx.log(Level::Warn, KIND, e.message, None).await;
        }
    }
    let on: Vec<UniPool> = v.on.into_iter().map(|x| x.0).collect();
    let mut left = Vec::new();
    match att::attach(pools, u, sink, on.clone()).await {
        Ok((_, Some(why))) => ctx.log(Level::Info, KIND, format!("вселенная DEX ↔ DEX: пул отклонён проверкой: {why}"), None).await,
        Ok(_) => {}
        Err(e) => {
            ctx.log(Level::Warn, KIND, format!("вселенная DEX ↔ DEX: подключение: {}", e.message), None).await;
            left = on;
        }
    }
    let attached = sink.known.lock().unwrap_or_else(|e| e.into_inner()).len();
    u.note(|s| {
        s.attached = attached;
        s.asleep += v.asleep;
        s.singletons += v.singletons;
    });
    left.extend(v.unpriced);
    left
}
