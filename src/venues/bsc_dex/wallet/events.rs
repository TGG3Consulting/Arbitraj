//! Файл: venues/bsc_dex/wallet/events.rs
//! Что делает: изменения баланса кошелька бота событиями (решение 76) — для зачисления перевода без опроса статуса.
//! Подписка logs «Transfer любого токена на кошелёк / с кошелька» у того же источника, что у пулов
//! (bsc.pool_events_source: WebSocket узла или квитанции блоков — node/source.rs), плюс баланс BNB по блокам, пока
//! ожидается BNB (events_native.rs). Перевод ждёт send.deposit_confirmations блоков (как статус депозита,
//! wallet/transfer_status.rs) и уходит ядру событием MarketEvent::Balance; отменённый реоргом до этого — снимается.
//! Решение 576 (бывш. 517 release-1216): выпуск — events_ready.rs, и не только по новой голове: лог, чей блок уже не выше головы, выпускается
//! сразу; при send.deposit_confirmations = 0 и голове ниже блока — голова поднимается по блоку с сверенным хешем
//! (events_lift.rs). Повтор лога (тот же tx, logIndex, blockHash) второго Balance не даёт. Для всех сетей площадки DEX.
//! Своё (транзакция от адреса кошелька: обмен, свой вывод) помечено own — это не зачисление и не «внешнее изменение».
//! Токены вне справочника монет бота (спам), обёртка BNB и токены с неразобранными decimals не обрабатываются вовсе —
//! ни запросов к узлу, ни событий ядру (счётчик — Debug в лог процесса).
//! Выключено (venue.balance_events не «да») — подписки нет, ждём изменения настроек. Пачка изменений — одно
//! переоткрытие подписки (решение 279: Watch::next_batch).
//! Кто вызывает: resubscribe_wallets.rs (задача подписки на рынок — по одной на кошелёк, решение 132).
//! От чего зависит: node/source.rs, events_log.rs, events_tx.rs, events_ready.rs, events_lift.rs,
//! events_native.rs, inflows.rs, node/req_trail.rs, signer.rs, pools/listen.rs.
//! Настройки: venue.balance_events, send.deposit_confirmations, send.deposit_head_lift (events_lift.rs), venue.ws_reconnect_pause_ms [bsc_dex];
//! bsc.pool_events_source (через node/source.rs).

use std::time::Duration;

use alloy_primitives::Address;
use serde_json::json;

use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::node::{req_trail::{self, Trail}, source::Link};
use super::super::pools::listen::Pools;
use super::events_ready::{self, Book, Rx, Source, Waiting};
use super::{events_lift, events_log, events_native::Native, inflows::Inflows, signer};

/// Работает постоянно (пока жива подписка на рынок). Ошибок не возвращает: всё — в журнал.
pub async fn run(p: Pools, inflows: Inflows) {
    let names = [
        "venue.balance_events",
        "bsc.pool_events_source",
        "send.deposit_confirmations",
        "dex.native_",
    ];
    let mut changes = p.ctx.watch(names.iter().map(|n| n.to_string()).collect());
    let mut told = String::new();
    loop {
        // Решение 449 (общее правило): номер изменения секретов до попытки — ключ кошелька закрыт, подписка заново сразу
        // при разблокировке, а не после venue.ws_reconnect_pause_ms.
        let mut secrets = super::super::secrets_wait::now();
        let why = match p.ctx.flag("venue.balance_events") {
            Ok(true) => match signer::address(&p.ctx) {
                Ok(wallet) => {
                    told.clear();
                    tokio::select! {
                        why = session(&p, &inflows, wallet) => why,
                        c = changes.next_batch() => match c {
                            None => return,
                            Some(_) => continue, // настройки изменились — подписка заново сразу
                        },
                    }
                }
                Err(e) => e.message,
            },
            Ok(false) => "venue.balance_events = нет — события кошелька не слушаются".into(),
            Err(e) => e.message,
        };
        if why != told {
            let msg = format!("События баланса кошелька «{}»: {why}", p.ctx.wallet_name());
            p.ctx.log(Level::Warn, "dex.balance_event", msg, None).await;
            told = why;
        }
        // Обрыв — переподключение после паузы; выключено или не задано — ждём изменения настроек.
        let pause = p.ctx.int("venue.ws_reconnect_pause_ms").ok();
        let wait = async {
            match pause {
                Some(ms) if p.ctx.flag("venue.balance_events").unwrap_or(false) => {
                    tokio::time::sleep(Duration::from_millis(ms)).await
                }
                _ => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = wait => {}
            c = changes.next_batch() => if c.is_none() { return },
            _ = super::super::secrets_wait::next(&mut secrets) => {}
        }
    }
}

/// send.deposit_confirmations площадки. Возвращает: число блоков. Ошибки: текст причины (не задана, хранилище).
fn need(p: &Pools) -> Result<u64, String> {
    p.ctx.int("send.deposit_confirmations").map_err(|e| e.message)
}

/// Одна сессия до обрыва. Принимает: окружение, ожидаемые поступления, кошелёк. Возвращает: причину конца.
async fn session(p: &Pools, inflows: &Inflows, wallet: Address) -> String {
    let conn = match Link::open(&p.ctx, &p.feed, &p.heads, &p.out, "wallet").await {
        Ok(c) => c,
        Err(e) => return e.message,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    for f in events_log::filters(wallet) {
        match conn.subscribe(json!(["logs", f])).await {
            Ok(mut sub) => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    while let Some(raw) = sub.rx.recv().await {
                        let _ = tx.send(raw.get().to_string());
                    }
                });
            }
            Err(e) => return e.message,
        }
    }
    drop(tx);
    let mut heads = p.heads.watch();
    let mut book = Book::default();
    let mut native = Native::default();
    let mut skipped: u64 = 0;
    loop {
        tokio::select! {
            raw = rx.recv() => {
                let Some(raw) = raw else { break };
                let mv = match serde_json::from_str(&raw).map_err(|e| e.to_string())
                    .and_then(|l| events_log::parse(&l, wallet)) {
                    Ok(Some(mv)) => mv,
                    Ok(None) => continue,
                    Err(why) => {
                        p.ctx.log(Level::Warn, "dex.balance_event", format!("Лог Transfer кошелька не разобран: {why}"), None).await;
                        continue;
                    }
                };
                // Решение 576: отменённый реоргом снимается по ключу с хешем блока (другая версия блока — другой ключ).
                let k = events_ready::key(&mv);
                if mv.removed {
                    book.pending.retain(|w| events_ready::key(&w.mv) != k);
                    book.emitted.remove(&k);
                    continue;
                }
                // Решение 576: повтор лога (уже ждёт или уже выпущен) — без запросов к узлу и без второго Balance.
                if book.seen(&k) {
                    continue;
                }
                // Токены вне справочника монет бота (спам, чужие токены), обёртка BNB и токены с неразобранными decimals
                // — не наши: без запросов к узлу, только счётчик в лог процесса (Debug).
                if !super::events_tx::known(&p.ctx, &p.tokens, mv.token) || book.bad.contains(&mv.token) {
                    skipped += 1;
                    tracing::debug!(token = %mv.token, skipped, "событие кошелька: токен не из справочника — пропущено");
                    continue;
                }
                super::super::place_cash::seen(p.ctx.place.id, wallet, mv.token); // 579 эт. 3: касса (после фильтра, М5).
                // Своя ли транзакция — по отправителю (eth_getTransactionReceipt.from). Не узнали — гадать нельзя:
                // ошибка в журнал, лог пропускается (решает опрос статуса).
                let trail = Trail::default();
                let t0 = events_ready::now_us();
                let own = req_trail::scope(trail.clone(), book.senders.own(&p.ctx, &mv, wallet)).await;
                let t1 = events_ready::now_us();
                let own = match own {
                    Ok(own) => own,
                    Err(e) => {
                        let msg = format!("Отправитель транзакции {} не прочитан: {} — событие пропущено, решает опрос", mv.tx, e.message);
                        p.ctx.log(Level::Warn, "dex.balance_event", msg, None).await;
                        continue;
                    }
                };
                let need = match need(p) { Ok(n) => n, Err(why) => return why };
                // Решение 576: голова отдельным оператором — watch::Ref не живёт через await.
                let h = heads.borrow().as_ref().map(|h| h.number);
                let t_push = events_ready::now_us();
                let mut w = Waiting { mv, own, head_seen: h, t_own: (t0, t1), t_push, lifted: None, trail };
                let top = match events_ready::rx_step(h, w.mv.block, need, events_lift::enabled(p)) {
                    Rx::Flush(top) => Some(top),
                    Rx::Lift => {
                        let r = req_trail::scope(w.trail.clone(), events_lift::lift(p, &w.mv)).await;
                        let top = r.is_ok().then_some(w.mv.block);
                        w.lifted = Some(r);
                        top
                    }
                    Rx::Wait => None,
                };
                book.pending.push(w);
                if let Some(top) = top {
                    events_ready::flush(p, inflows, &mut book, wallet, top, need, Source::Rx).await;
                }
            }
            r = heads.changed() => {
                if r.is_err() { return "головы сети остановлены".into() }
                let Some(n) = heads.borrow_and_update().as_ref().map(|h| h.number) else { continue };
                let need = match need(p) { Ok(n) => n, Err(why) => return why };
                let Some(done) = n.checked_sub(need) else { continue };
                events_ready::flush(p, inflows, &mut book, wallet, n, need, Source::Heads).await;
                match native.step(&p.ctx, inflows, wallet, done).await {
                    Ok(Some(b)) => { let _ = p.out.send(MarketEvent::Balance(b)).await; }
                    Ok(None) => {}
                    Err(e) => p.ctx.log(Level::Warn, "dex.balance_event", format!("Баланс {}: {}", super::super::gas_ticker::label(&p.ctx), e.message), None).await,
                }
            }
        }
    }
    conn.end_reason()
        .unwrap_or_else(|| "подписки закрыты".into())
}
