//! Файл: venues/bsc_dex/check/hook_watch.rs
//! Что делает: решение 617 (крючки) — фоновая сверка кода крючков пулов V4 / Infinity (check/hook_code.rs), чтобы перед
//! ордером новых запросов не было:
//! - старт, начало каждой сессии событий и каждые hooks.recheck_interval_s — отпечатки всех крючков реестра заново; пул с
//!   новым крючком — отпечаток этого крючка сразу;
//! - событие Upgraded / BeaconUpgraded от крючка или Upgraded от его beacon (тем же источником, что события пулов,
//!   bsc.pool_events_source: при квитанциях блоков — без запросов) — пулы этих
//!   крючков закрыты сразу (hook_code.rs suspect), отпечатки читаются на блоке события.
//!
//! Отпечаток сменился — строка журнала с «было — стало», факты проб через исполнитель перестают действовать
//! (exec/executor/pool_pass.rs), влияние крючка ждёт нового замера (quote/hook_code_gate.rs), и то и другое начинается сразу — у
//! рынка и у вселенной (check/hook_news.rs).
//! Крючков нет — ни подписки, ни запросов. Узел не ответил — отпечатки прежние, сессия — заново после паузы.
//! Кто вызывает: check/pass_cycle.rs (run — рядом с пробами; рынок и вселенная — каждый по своим пулам, снимок общий).
//! От чего зависит: check/{hook_code, hook_read}.rs, node/source.rs (Link), pools/{listen, registry}.rs, settings_wait.rs.
//! Настройки: hooks.recheck_interval_s (вся система), venue.ws_reconnect_pause_ms, bsc.pool_events_source, dex.verify_batch [площадка].

use std::collections::BTreeSet;
use std::time::Duration;

use alloy::sol_types::SolEvent;
use alloy_primitives::Address;
use serde_json::json;
use tokio::sync::mpsc;

use crate::gateway::errors::GatewayResult;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::super::node::source::Link;
use super::super::pools::listen::Pools;
use super::super::settings_wait;
use super::hook_code::{self, Ident, News};
use super::hook_read::IProxy;

/// Крючки пулов реестра (без повторов). Ошибок нет.
pub fn hooks(p: &Pools) -> BTreeSet<Address> {
    let of = |e: &super::super::pools::registry::Entry| e.key.as_ref().map(|k| k.hooks()).filter(|h| !h.is_zero());
    p.reg.matching(|e| of(e).is_some()).iter().filter_map(|e| of(e)).collect()
}

/// Адреса, чьи события слушаются: крючки реестра и их beacon (из снимка). Ошибок нет.
pub fn sources(venue: &'static str, list: &BTreeSet<Address>) -> BTreeSet<Address> {
    let beacons = list.iter().filter_map(|h| hook_code::get(venue, *h)).map(|s| s.ident.beacon).filter(|b| !b.is_zero());
    list.iter().copied().chain(beacons).collect()
}

/// Задача сверки (см. шапку). Работает постоянно. Ошибок нет: всё — в журнал.
pub async fn run(p: Pools) {
    // Решение 639: крючков нет при стольких пулах — до нового пула реестр по сигналу не обходится.
    let mut none = None;
    while !p.out.is_closed() {
        let ready = p.signals.ready.notified();
        tokio::pin!(ready);
        ready.as_mut().enable();
        let n = p.reg.own_len();
        if none == Some(n) || hooks(&p).is_empty() {
            none = Some(n);
            ready.await;
            continue;
        }
        let Err(why) = session(&p).await else { continue };
        let msg = format!("Код крючков: {why} — отпечатки прежние, сверка заново после паузы");
        p.signals.once(&p.ctx, Level::Warn, "dex.check", msg).await;
        let read = || p.ctx.int("venue.ws_reconnect_pause_ms");
        let Some(ms) = settings_wait::until_ok(&p.ctx, "Код крючков", "dex.check", read).await else { return };
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

/// Одна сессия: подписка и отпечатки всех крючков, затем события и новые крючки (к той же связи). Возвращает: Ok — вышел
/// hooks.recheck_interval_s, следующая сессия перечитает всё. Ошибки (текст): узел, источник событий, настройка.
async fn session(p: &Pools) -> Result<(), String> {
    let conn = Link::open(&p.ctx, &p.feed, &p.heads, &p.out, "hook_code").await.map_err(|e| e.message)?;
    let (tx, mut rx) = mpsc::unbounded_channel::<Option<String>>();
    let mut known = BTreeSet::new();
    let mut grown = None;
    let secs = p.ctx.settings.integer("hooks.recheck_interval_s", At::default()).map_err(|e| e.message)?;
    let until = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        // Подписка на «пул готов» — до сверки состава: сигнал во время чтения не теряется.
        let ready = p.signals.ready.notified();
        tokio::pin!(ready);
        ready.as_mut().enable();
        // Решение 639: крючок пула не меняется (он в PoolKey), новый приходит только с новым пулом, новый beacon — только
        // после события ниже: иначе обход всего реестра на каждый сигнал лишний. Замену пула при том же числе ловит
        // следующая сессия (hooks.recheck_interval_s).
        let n = p.reg.own_len();
        if grown != Some(n) {
            grow(p, &conn, &tx, &mut known).await?;
            grown = Some(n);
        }
        let (who, block) = tokio::select! {
            () = tokio::time::sleep_until(until) => return Ok(()),
            () = &mut ready => continue,
            raw = rx.recv() => {
                let Some(Some(raw)) = raw else {
                    return Err(conn.end_reason().unwrap_or_else(|| "подписка закрыта".into()));
                };
                let log = serde_json::from_str::<alloy::rpc::types::Log>(&raw).map_err(|e| format!("лог не разобран: {e}"))?;
                // Чтение — на блоке события: отставший узел ответит ошибкой, а не старым кодом. Реорг — последний блок.
                let block = log.block_number.filter(|_| !log.removed).map_or_else(|| "latest".into(), |n| format!("{n:#x}"));
                let who = touched(p.ctx.place.id, &hooks(p), log.address());
                let event = (log.block_number.unwrap_or_default(), log.log_index.unwrap_or_default());
                who.iter().for_each(|h| hook_code::suspect(p.ctx.place.id, *h, event));
                (who, block)
            }
        };
        refresh(p, &who, &block).await.map_err(|e| e.message)?;
        grown = None;
    }
}

/// Новые адреса (крючки и beacon): подписка, затем отпечатки их крючков (подписка — до чтения, смена не теряется). Beacon
/// узнаётся чтением — поэтому до тех пор, пока новых нет. Ошибки (текст): источник событий, узел.
async fn grow(
    p: &Pools,
    conn: &Link,
    tx: &mpsc::UnboundedSender<Option<String>>,
    known: &mut BTreeSet<Address>,
) -> Result<(), String> {
    loop {
        let list = hooks(p);
        let new: BTreeSet<Address> = sources(p.ctx.place.id, &list).difference(known).copied().collect();
        if new.is_empty() {
            return Ok(());
        }
        let topics = [IProxy::Upgraded::SIGNATURE_HASH, IProxy::BeaconUpgraded::SIGNATURE_HASH];
        let filter = json!({ "address": &new, "topics": [topics] });
        let sub = conn.subscribe(json!(["logs", filter])).await.map_err(|e| e.message)?;
        let tx = tx.clone();
        tokio::spawn(async move {
            // Рыночная лента — только forward (решение 620, П9): лог подтверждается сразу, ожиданий между логами нет.
            let out = tx.clone();
            sub.rx.forward(move |raw| out.send(Some(raw.get().to_string())).is_ok()).await;
            let _ = tx.send(None);
        });
        let mut who: Vec<Address> = new.iter().flat_map(|a| touched(p.ctx.place.id, &list, *a)).collect();
        who.sort();
        who.dedup();
        refresh(p, &who, "latest").await.map_err(|e| e.message)?;
        known.extend(new);
    }
}

/// Крючки, которых касается событие адреса: сам крючок или крючки его beacon. Ошибок нет.
pub fn touched(venue: &'static str, all: &BTreeSet<Address>, from: Address) -> Vec<Address> {
    let by = |h: &&Address| **h == from || hook_code::get(venue, **h).is_some_and(|s| s.ident.beacon == from);
    all.iter().filter(by).copied().collect()
}

/// Отпечатки с узла в снимок; сменившиеся — журнал (проверяющих будит сам снимок — check/hook_news.rs). Ошибки: узел,
/// dex.verify_batch.
async fn refresh(p: &Pools, list: &[Address], block: &str) -> GatewayResult<()> {
    if list.is_empty() {
        return Ok(());
    }
    for now in hook_code::read(&p.ctx, list, block).await? {
        if let News::Changed(was) = hook_code::note(p.ctx.place.id, now) {
            p.ctx.log(Level::Warn, "dex.check", changed_text(&was, &now), None).await;
        }
    }
    Ok(())
}

/// Строка журнала о смене. Ошибок нет.
pub fn changed_text(was: &Ident, now: &Ident) -> String {
    format!(
        "Крючок {:#x}: код сменился — хеш {} → {}, реализация {:#x} → {:#x} (хеш {} → {}); его пулы закрыты до новой \
         пробы (решение 617)",
        now.hook, was.code, now.code, was.implementation, now.implementation, was.logic, now.logic
    )
}
