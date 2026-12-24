//! Файл: venues/bsc_dex/check/router_scan.rs
//! Что делает: решение 625 (К31) — фоновый поиск пар V2, пускающих только свой роутер (pools/router_only.rs), до сделок:
//! - после старта на каждую DEX со своим роутером (dex.router, простые пары V2) — одна прямая симуляция. Прошла — остальные пары
//!   DEX не спрашиваются. Откатилась — проверяются все её пары, каждая сама (check/quoter_fee_router.rs tried): признак одной
//!   на другие не переносится. Ответ «о роутере не говорит» — образцом берётся следующая пара;
//! - раз в hooks.recheck_interval_s — код роутера DEX (один eth_getCode) и пары с признаком: прямой обмен прошёл — признак
//!   снимается;
//! - сменился dex.router или код роутера — DEX проверяется заново, начиная с пар с признаком;
//! - между проходами — «пул готов» и изменение настроек: проверяются только ещё не проверенные пары.
//!
//! Симуляции идут по одной; класс очереди узла — Background (самый низкий), его ставит запуск. Сделка их не ждёт: пока признака
//! нет, всё как раньше. Узел не ответил — проход прерван, непроверенное ждёт следующего прохода.
//! Вход — доля PROBE резерва расчётного токена: пускает ли пара отправителя, от суммы не зависит, а вход даёт сама пара.
//! Кто вызывает: pools/{market, universe_pools}.rs — with_pass, вместе с пробой пулов менеджера (check/pass_cycle.rs).
//! От чего зависит: check/{pass_cycle, quoter_fee_router, recheck}.rs, pools/{listen, router_only, v2_router_fee}.rs,
//! node/heads.rs, settings_wait.rs.
//! Настройки: hooks.recheck_interval_s (вся система); dex.router [DEX]; dex.quoter_max_diff_pct [bsc_dex].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, B256, U256};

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

/// Вход симуляции — резерв, делённый на это число (как в записи tests/data/router_only_625).
const PROBE: u8 = 100;

/// Что известно о DEX: на каком роутере и коде, был ли отказ прямого обмена, прошёл ли образец, какие пары проверены.
#[derive(Default)]
struct Dex {
    router: Address,
    code: B256,
    refused: bool,
    passed: bool,
    seen: HashSet<PoolRef>,
}

/// Проверять ли пару. `marked` — признак стоит, `new` — на этом роутере и коде ещё не проверялась, `full` — проход по
/// интервалу. Чистая. Ошибок нет.
fn due(marked: bool, new: bool, full: bool, (refused, passed): (bool, bool)) -> bool {
    if marked {
        full || new
    } else {
        new && (refused || !passed)
    }
}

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
        pass(&p, &mut book, true).await;
        let read = || {
            let s = &p.ctx.settings;
            s.integer("hooks.recheck_interval_s", At::default())
                .map(Duration::from_secs)
        };
        let what = "Поиск пар, пускающих только свой роутер";
        let Some(d) = settings_wait::until_ok(&p.ctx, what, "dex.check", read).await else {
            return;
        };
        let until = tokio::time::Instant::now() + d;
        loop {
            if p.out.is_closed() {
                return;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                _ = &mut ready => {
                    ready.set(p.signals.ready.notified());
                    ready.as_mut().enable();
                }
                c = changes.next() => {
                    let Some(c) = c else { return };
                    settings_wait::drain(c, &mut changes);
                }
            }
            pass(&p, &mut book, false).await;
        }
    }
}

/// Проход по DEX. `full` — перечитать код роутеров и перепроверить пары с признаком. Данные пулов отстают — прохода нет
/// (решение 72). Ошибок нет: узел не ответил — конец прохода.
async fn pass(p: &Pools, book: &mut HashMap<&'static str, Dex>, full: bool) {
    if p.lag.busy() {
        return;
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
    for (id, list) in by {
        let Ok(router) = p.ctx.dex_addr("dex.router", id) else {
            continue;
        };
        let d = book.entry(id).or_default();
        if full || d.router != router {
            let Ok((block, _)) = p.heads.at(&p.ctx).await else {
                return;
            };
            let code = match quoter_fee_router::code(&p.ctx, router, block).await {
                Ok(Some(c)) => c,
                Ok(None) => continue,
                Err(_) => return,
            };
            if (d.router, d.code) != (router, code) {
                *d = Dex {
                    router,
                    code,
                    ..Dex::default()
                };
            }
        }
        if !dex(p, d, list, full).await {
            return;
        }
    }
}

/// Пары одной DEX: сначала с признаком, затем остальные. Возвращает: false — узел не ответил. Ошибок нет.
async fn dex(p: &Pools, d: &mut Dex, mut list: Vec<Arc<Entry>>, full: bool) -> bool {
    let venue = p.ctx.place.id;
    list.sort_by_key(|e| !router_only::on(venue, &e.pool.reference));
    for e in list {
        let r = &e.pool.reference;
        let marked = router_only::on(venue, r);
        d.refused |= marked;
        if !due(marked, !d.seen.contains(r), full, (d.refused, d.passed)) {
            continue;
        }
        let PoolState::V2 { reserve0, reserve1 } = &e.pool.state else {
            continue;
        };
        let reserve = if e.usdt == e.pool.token0 {
            reserve0
        } else {
            reserve1
        };
        let amount = *reserve / U256::from(PROBE);
        if amount.is_zero() {
            continue;
        }
        let Ok((block, _)) = p.heads.at(&p.ctx).await else {
            return false;
        };
        match quoter_fee_router::tried(&p.ctx, &e, block, e.usdt, amount).await {
            Ok((_, Way::Direct)) => d.passed = true,
            Ok((_, Way::Router | Way::Refused)) => d.refused = true,
            Err((NO_NODE, _)) => return false,
            Ok((_, Way::Unclear)) | Err(_) => {}
        }
        d.seen.insert(r.clone());
    }
    true
}

#[cfg(test)]
#[path = "router_scan_tests.rs"]
mod tests;
