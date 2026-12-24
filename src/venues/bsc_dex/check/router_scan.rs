//! Файл: venues/bsc_dex/check/router_scan.rs
//! Что делает: решение 625 (К31) — фоновый поиск пар V2, пускающих только свой роутер (pools/router_only.rs), до сделок:
//! - после старта на каждую DEX со своим роутером (dex.router, простые пары V2) — одна прямая симуляция. Прошла — остальные пары
//!   DEX не спрашиваются. Пара пускает только роутер — проверяются все пары этой DEX, каждая сама (check/quoter_fee_router.rs tried):
//!   признак одной на другие не переносится. Ответ о роутере не говорит (откатились оба пути, отказ K) — образцом берётся следующая;
//! - раз в hooks.recheck_interval_s — код роутера DEX (один eth_getCode) и закрытые стороны пар с признаком;
//! - сменился dex.router или код роутера — DEX проверяется заново, начиная с пар с признаком;
//! - между проходами — «пул готов» и изменение настроек: проверяются только ещё не проверенные пары;
//! - сбой узла — пауза dex.verify_retry_s у этой DEX (не задана — до следующего полного прохода), пара со сбоем — в конец очереди.
//!   Прочие DEX идут дальше.
//!
//! Симуляции идут по одной; класс очереди узла — Background (самый низкий), его ставит запуск. Сделка их не ждёт: пока признака
//! нет, всё как раньше. Что известно о DEX и кого спрашивать — router_scan_book.rs.
//! Вход — доля PROBE резерва токена входа: пускает ли пара отправителя, от суммы не зависит, а вход даёт сама пара.
//! Кто вызывает: pools/{market, universe_pools}.rs — with_pass, вместе с пробой пулов менеджера (check/pass_cycle.rs).
//! От чего зависит: check/{pass_cycle, quoter_fee_router, recheck, router_scan_book}.rs, pools/{listen, router_only, v2_router_fee}.rs,
//! node/heads.rs, settings_wait.rs.
//! Настройки: hooks.recheck_interval_s (вся система); dex.router [DEX]; dex.verify_retry_s, dex.quoter_max_diff_pct [площадка].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use tokio::time::Instant;

use crate::core::types::{PoolRef, PoolState};
use crate::settings::read::At;

use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::pools::{router_only, v2_router_fee};
use super::super::settings_wait;
use super::pass_cycle;
use super::quoter_fee_pair::NO_NODE;
use super::quoter_fee_router::{self, Way};
use super::recheck::Queue;
use super::router_scan_book::Dex;

/// Вход симуляции — резерв, делённый на это число (как в записи tests/data/router_only_625).
const PROBE: u8 = 100;
/// Повтор после сбоя узла — та же настройка, что у проверки пулов справочника.
const RETRY: &str = "dex.verify_retry_s";

/// Проба пулов менеджера и этот поиск — одной фоновой задачей подписки. Ошибок нет.
pub async fn with_pass(p: Pools, queue: Queue) {
    tokio::join!(pass_cycle::run(p.clone(), queue), run(p));
}

/// Задача поиска (см. шапку). Не задан интервал — ждёт настройку. Ошибок нет.
async fn run(p: Pools) {
    let mut book = HashMap::new();
    let mut changes = settings_wait::watch(&p.ctx);
    // Подписка на «пул готов» — до прохода: сигнал во время прохода не теряется.
    let ready = p.signals.ready.notified();
    tokio::pin!(ready);
    ready.as_mut().enable();
    loop {
        let mut again = pass(&p, &mut book, true).await;
        let read = || {
            let s = &p.ctx.settings;
            s.integer("hooks.recheck_interval_s", At::default())
                .map(Duration::from_secs)
        };
        let what = "Поиск пар, пускающих только свой роутер";
        let Some(d) = settings_wait::until_ok(&p.ctx, what, "dex.check", read).await else {
            return;
        };
        let until = Instant::now() + d;
        loop {
            if p.out.is_closed() {
                return;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                // Пауза после сбоя узла вышла — повтор.
                _ = tokio::time::sleep_until(again.unwrap_or(until)), if again.is_some() => {}
                _ = &mut ready => {
                    ready.set(p.signals.ready.notified());
                    ready.as_mut().enable();
                }
                c = changes.next() => {
                    let Some(c) = c else { return };
                    settings_wait::drain(c, &mut changes);
                }
            }
            again = pass(&p, &mut book, false).await;
        }
    }
}

/// Проход по DEX. `full` — перечитать код роутеров и перепроверить пары с признаком. Данные пулов отстают — прохода нет
/// (решение 72). Сбой узла на одной DEX — её пауза RETRY, остальные идут дальше. Возвращает: когда ближайший повтор. Ошибок нет.
async fn pass(p: &Pools, book: &mut HashMap<&'static str, Dex>, full: bool) -> Option<Instant> {
    if p.lag.busy() {
        return None;
    }
    let ours = |e: &Entry| e.valid && !e.asleep && v2_router_fee::plain(e);
    let list = p.reg.matching(ours);
    let refs = list.iter().map(|e| e.pool.reference.clone()).collect();
    let mine: HashSet<PoolRef> = p.keep_refs(refs).into_iter().collect();
    let mut by: BTreeMap<&'static str, Vec<Arc<Entry>>> = BTreeMap::new();
    for e in list {
        if mine.contains(&e.pool.reference) {
            by.entry(e.family.id).or_default().push(e);
        }
    }
    let mut again = None;
    for (id, list) in by {
        let Ok(router) = p.ctx.dex_addr("dex.router", id) else {
            continue;
        };
        let d = book.entry(id).or_default();
        if !full && d.held(router, Instant::now()) {
            again = [again, d.again()].into_iter().flatten().min();
            continue;
        }
        let done = async {
            if full || d.router != router {
                let (block, _) = p.heads.at(&p.ctx).await.map_err(|_| ())?;
                // Кода по адресу нет — как сбой: пауза, а не вопрос на каждый «пул готов».
                let code = quoter_fee_router::code(&p.ctx, router, block).await;
                d.on(router, code.ok().flatten().ok_or(())?);
            }
            dex(p, d, list, full).await
        };
        let failed = done.await.is_err();
        let retry = p.ctx.int(RETRY).ok().map(Duration::from_secs);
        d.hold(router, failed, retry.map(|t| Instant::now() + t));
        again = [again, d.again()].into_iter().flatten().min();
    }
    again
}

/// Пары одной DEX: сначала с признаком (все закрытые стороны), последними — те, на которых узел ответил сбоем. Ошибки: Err —
/// сбой узла, остальное ждёт повтора.
async fn dex(p: &Pools, d: &mut Dex, mut list: Vec<Arc<Entry>>, full: bool) -> Result<(), ()> {
    let venue = p.ctx.place.id;
    list.sort_by_key(|e| d.rank(router_only::on(venue, &e.pool.reference), &e.pool.reference));
    for e in list {
        let r = &e.pool.reference;
        let closed = router_only::sides(venue, r);
        d.closed |= !closed.is_empty();
        if !d.due(!closed.is_empty(), r, full) {
            continue;
        }
        let mut sides: Vec<Address> = closed.iter().map(|m| m.token_in).collect();
        if sides.is_empty() {
            sides.push(e.usdt);
        }
        let mut n = 0;
        while let Some(token_in) = sides.get(n).copied() {
            n += 1;
            match side(p, &e, token_in).await {
                Ok(Way::Direct) => d.passed = true,
                Ok(Way::Router) => {
                    d.closed = true;
                    // Закрыта одна сторона — смотрим и другую: признак снимется, только когда откроются обе.
                    let other = if token_in == e.usdt { e.coin } else { e.usdt };
                    if !sides.contains(&other) {
                        sides.push(other);
                    }
                }
                Ok(Way::Refused | Way::Unclear) => {}
                Err(()) => {
                    d.failed.insert(r.clone());
                    return Err(());
                }
            }
        }
        d.failed.remove(r);
        d.seen.insert(r.clone());
    }
    Ok(())
}

/// Одна сторона пары. Ошибки: Err — сбой узла (нет головы, симуляция не выполнена).
async fn side(p: &Pools, e: &Entry, token_in: Address) -> Result<Way, ()> {
    let PoolState::V2 { reserve0, reserve1 } = &e.pool.state else {
        return Ok(Way::Unclear);
    };
    let reserve = if token_in == e.pool.token0 { reserve0 } else { reserve1 };
    let amount = *reserve / U256::from(PROBE);
    if amount.is_zero() {
        return Ok(Way::Unclear);
    }
    let (block, _) = p.heads.at(&p.ctx).await.map_err(|_| ())?;
    match quoter_fee_router::tried(&p.ctx, e, block, token_in, amount).await {
        Ok((_, way)) => Ok(way),
        Err((NO_NODE, _)) => Err(()),
        Err(_) => Ok(Way::Unclear),
    }
}
