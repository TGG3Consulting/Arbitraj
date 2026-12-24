//! Файл: venues/bsc_dex/check/pass_cycle.rs
//! Что делает: решение 401 (t186) — проба пулов менеджера через исполнитель кошельков. Ревью t186 (Н2): ОТДЕЛЬНАЯ задача
//! (pools/market.rs, класс Background очереди узла node/pace.rs — после сделок, проверок монет и крючков и котировок),
//! не внутри цикла крючков: обычные проверки крючков B/C пробы не ждут. Своего опроса нет:
//! - полный проход — раз в hooks.recheck_interval_s (та же настройка, что у цикла крючков);
//! - между проходами — очередь check/recheck.rs (pass): «Перепроверить» монеты, «новые пулы» и (ревью Н5) «налоги монеты
//!   проверены» (check/tax_cycle.rs) — пробуются её пулы, у которых итога ещё нет, он «не проверено» или метка отката;
//! - решение 449 (общее правило): разблокировка или изменение секретов — неустоявшиеся итоги (в том числе «не проверено»
//!   из-за закрытого ключа кошелька) пробуются сразу, а не через hooks.recheck_interval_s;
//! - С1 (арбитр 28.11.2026): «пул готов» (подписка до прохода) — пулы, ставшие достоверными после прохода задачи (поздние:
//!   поиск по фабрикам, новые пулы; check/fresh.rs), пробуются сразу, а не через hooks.recheck_interval_s.
//!
//! Порядок прохода (ревью Н2): сначала пулы с меткой отката сделки, затем пулы, которые котируются (не спят — pools/depth.rs:
//! спящий пул в котировку и сигналы не идёт, quote/select.rs), спящие — последними.
//! Пробуется пул шага менеджера (вид 19 / 20 / 21, Infinity Stable) с формой шага (entry.rs shape: ключ, валюты ERC-20 =
//! пара записи) — для КАЖДОГО кошелька с исполнителем v3 (версия «v3» у записи кошелька), если класс шага записью не
//! принят (решение 400: с крючком, Infinity Stable, Bin) или пул помечен откатом пробы сделки (pool_pass.rs on_sim).
//! Итог — факт pool_pass.rs; журнал dex.check — при смене итога (первый итог — «проходит» и «отвергнут», «не проверено» —
//! молча). Котировка читает факт напрямую (снимок pool_pass::kind) при каждом расчёте — отдельного сигнала не нужно.
//! Сбой узла, настройки или ключа — прежний факт остаётся; прежнего нет — «не проверено» с причиной.
//! Нагрузка: за полный проход — пулов-кандидатов × кошельков с v3 × 2 eth_simulateV1 подряд, по одной (оценка — заметка
//! t186 и docs/TASKS.md); пока ни у одного кошелька нет v3 — ни одной пробы.
//! Кто вызывает: pools/market.rs (запуск при подписке). Рядом, той же задачей, — поиск пар «только свой роутер» (router_scan.rs).
//! От чего зависит: check/{pass_probe, taxes_util, recheck}.rs, exec/executor/{entry, live_proof, pool_pass}.rs,
//! pools/{listen, exec_kind, families}.rs, settings_wait.rs, settings/accounts.
//! Настройки: hooks.recheck_interval_s (вся система); через pass_probe — check.probe_usdt, dex.quoter_max_diff_pct,
//! dex.deadline_s.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::Address;
use chrono::Utc;

use crate::core::types::PoolRef;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::super::exec::executor::code::Version;
use super::super::exec::executor::pool_pass::{self, Fact, State};
use super::super::exec::executor::{entry, live_proof};
use super::pass_flash::Pair;
use super::super::pools::exec_kind;
use super::super::pools::families::Proto;
use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::settings_wait;
use super::fresh::Fresh;
use super::pass_judge;
use super::pass_probe;
use super::recheck::Queue;
use super::taxes_util::Sources;

/// Фоновая задача подписки: пробы пулов и поиск пар, пускающих только свой роутер (решение 625). Ошибок нет.
pub async fn run(p: Pools, queue: Queue) {
    tokio::join!(probes(p.clone(), queue), super::router_scan::run(p));
}

/// Задача проб (см. шапку). Работает постоянно; не задан интервал — ждёт настройку (settings_wait.rs). Ошибок нет.
async fn probes(p: Pools, queue: Queue) {
    // С1 (арбитр 28.11.2026): пулы, проверенные проходом этой задачи; поздние (поиск по фабрикам, новые) — по «пул готов».
    let mut fresh = Fresh::default();
    // Подписка на «пул готов» — до прохода (как check/quoter_cycle.rs): сигнал во время прохода не теряется.
    let ready = p.signals.ready.notified();
    tokio::pin!(ready);
    ready.as_mut().enable();
    // Решение 449 (общее правило): номер изменения секретов на старте — пробы, отказавшие из-за закрытого ключа
    // кошелька («не проверено»), повторяются сразу при разблокировке.
    let mut secrets = super::super::secrets_wait::now();
    loop {
        full(&p, &mut fresh).await;
        if p.out.is_closed() {
            return;
        }
        let read = || {
            let s = p
                .ctx
                .settings
                .integer("hooks.recheck_interval_s", At::default());
            s.map(Duration::from_secs)
        };
        let Some(d) =
            settings_wait::until_ok(&p.ctx, "Проба пулов через исполнитель", "dex.check", read)
                .await
        else {
            return;
        };
        let until = tokio::time::Instant::now() + d;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                _ = queue.notified() => {
                    let (coins, new_pools) = queue.take();
                    woken(&p, &coins, new_pools).await;
                    if p.out.is_closed() {
                        return;
                    }
                }
                // С1: пул стал достоверным (прочитан при старте, поздний — от поиска по фабрикам или новый) — проба
                // пулов, ещё не пройденных этой задачей. Раньше «новые пулы» (recheck.rs) приходили до первого чтения,
                // each() пропускал недостоверные, и поздний пул ждал полного прохода hooks.recheck_interval_s.
                _ = &mut ready => {
                    ready.set(p.signals.ready.notified());
                    ready.as_mut().enable();
                    late(&p, &mut fresh).await;
                    if p.out.is_closed() {
                        return;
                    }
                }
                // Решение 449 (общее правило): секреты разблокировали или изменили — неустоявшиеся итоги (нет итога,
                // «не проверено» — в том числе «Секреты не разблокированы») пробуются сразу, как «новые пулы».
                _ = super::super::secrets_wait::next(&mut secrets) => {
                    woken(&p, &HashSet::new(), true).await;
                    if p.out.is_closed() {
                        return;
                    }
                }
            }
        }
    }
}

/// Полный проход: все пулы-кандидаты в порядке шапки; достоверные пулы реестра отмечаются пройденными (С1). Нет
/// исполнителей — отметок нет (пулы пробуются, как только исполнитель появится и придёт сигнал). Ошибок нет.
async fn full(p: &Pools, fresh: &mut Fresh) {
    let Some((xs, pairs)) = executors(p) else { return };
    for r in fresh.due(p, |_| false) {
        fresh.mark(&r);
    }
    let all = p.keep_refs(p.reg.refs()).into_iter().filter_map(|r| p.reg.entry(&r)); // решение 563 (Н7)
    each(p, ordered(p.ctx.place.id, &xs, all), false, &pairs).await;
}

/// С1: проба достоверных пулов, ещё не пройденных задачей (поздние пулы), — только неустоявшиеся итоги, как «новые
/// пулы». Принимает: состояние пулов, отметки. Ошибок нет.
async fn late(p: &Pools, fresh: &mut Fresh) {
    let Some((xs, pairs)) = executors(p) else { return };
    let due = fresh.due(p, |_| false);
    if due.is_empty() {
        return;
    }
    for r in &due {
        fresh.mark(r);
    }
    let list = ordered(
        p.ctx.place.id,
        &xs,
        due.iter().filter_map(|r| p.reg.entry(r)),
    );
    each(p, list, true, &pairs).await;
}

/// Внеочередной проход по очереди (ревью Н5): пулы переданных монет и при «новых пулах» — все, но только у кошельков,
/// где итога нет, он «не проверено» или метка отката сделки. Ошибок нет.
async fn woken(p: &Pools, coins: &HashSet<Address>, new_pools: bool) {
    let Some((xs, pairs)) = executors(p) else { return };
    let all = p.keep_refs(p.reg.refs()).into_iter().filter_map(|r| p.reg.entry(&r)); // решение 563 (Н7)
    let list = ordered(
        p.ctx.place.id,
        &xs,
        all.filter(|e| new_pools || coins.contains(&e.coin)),
    );
    each(p, list, true, &pairs).await;
}

/// Пробы по списку (запись реестра — свежая, на момент пробы). Принимает: состояние пулов, пулы, только неустоявшиеся.
/// Ошибок нет.
async fn each(p: &Pools, list: Vec<PoolRef>, unsettled: bool, pairs: &[Pair]) {
    let sources = Sources::default();
    for r in list {
        let Some(e) = p.reg.get(&r).filter(|e| e.valid) else {
            continue;
        };
        pool(p, &sources, &e, unsettled, pairs).await;
        if p.out.is_closed() {
            return;
        }
    }
}

/// Исполнители v3 кошельков. None — ни у одного кошелька нет v3 (проб нет, реестр не обходится) или данные пулов
/// отстают (решение 72: вердикта нет). Ошибок нет.
fn executors(p: &Pools) -> Option<(Vec<Address>, Vec<Pair>)> {
    // Решение 432: исполнители этой площадки DEX (её сети).
    // Решение 566: и исполнители допущенных заёмщиков FlashCycle; суд З2 — пары один раз на проход (check/pass_flash.rs).
    let pairs = super::pass_flash::pairs(&p.ctx);
    let xs: Vec<Address> = pairs.iter().map(|q| q.2).collect();
    (!xs.is_empty() && !p.lag.busy()).then_some((xs, pairs))
}

/// Пулы-кандидаты (шаг менеджера, достоверные) по порядку: метка отката, не спят, спят. Принимает: исполнители v3,
/// записи реестра (без копий); площадка DEX — первым аргументом (решение 435). Ошибок нет.
fn ordered(
    venue: &'static str,
    xs: &[Address],
    pools: impl Iterator<Item = Arc<Entry>>,
) -> Vec<PoolRef> {
    let mut list: Vec<(u8, PoolRef)> = pools
        .filter(|e| e.valid)
        .filter(|e| entry::shape(e).is_ok_and(|(k, _, _)| k.singleton()))
        .map(|e| {
            let rank = if marked(venue, xs, &e.pool.reference) {
                0
            } else if e.asleep {
                2
            } else {
                1
            };
            (rank, e.pool.reference.clone())
        })
        .collect();
    list.sort_by_key(|(rank, _)| *rank);
    list.into_iter().map(|(_, r)| r).collect()
}

/// Есть ли у пула метка отката пробы сделки у какого-либо из исполнителей площадки DEX. Ошибок нет.
fn marked(venue: &'static str, xs: &[Address], r: &PoolRef) -> bool {
    xs.iter().any(|x| {
        pool_pass::get(venue, *x, r)
            .is_some_and(|f| matches!(f.state, State::Rejected { deal: true, .. }))
    })
}

/// Проба пула через исполнители всех кошельков с v3. Принимает: состояние пулов, источники встречного токена прохода,
/// пул, только ли неустоявшиеся итоги (нет итога, «не проверено», метка отката). Ошибок нет.
async fn pool(p: &Pools, sources: &Sources, e: &Entry, unsettled: bool, pairs: &[Pair]) {
    let Ok((k, _, hooks)) = entry::shape(e) else {
        return;
    };
    if !k.singleton() {
        return;
    }
    let stable = e.family.proto == Proto::InfinityStable;
    let r = &e.pool.reference;
    // Решение 566: пары «исполнитель — владелец» — и исполнитель заёмщика FlashCycle (check/pass_flash.rs).
    for (w, ctx, x, ver, owner) in pairs {
        let (x, ver, owner) = (*x, *ver, *owner);
        // Решение 441 (ревью, п. 1): запись сверяется с кодом версии исполнителя этого кошелька (v3 или v4).
        // Решение 461: и записью сети площадки (dex.evm_chain_id).
        let chain = live_proof::chain_of(&p.ctx);
        let accepted =
            live_proof::accepted_for(ver.unwrap_or(Version::V3), chain, k, stable, hooks);
        let prev = pool_pass::get(p.ctx.place.id, x, r);
        let deal = matches!(
            prev.as_ref().map(|f| &f.state),
            Some(State::Rejected { deal: true, .. })
        );
        let settled = matches!(
            prev.as_ref().map(|f| &f.state),
            Some(State::Passed | State::Rejected { deal: false, .. })
        );
        if (accepted && !deal) || (unsettled && settled) {
            continue;
        }
        if !exec_kind::via_executor(ctx, e.family) {
            continue;
        }
        let state = match pass_probe::run(p, ctx, sources, e, (x, k, hooks), owner).await {
            Ok((o, block)) => (pass_judge::state_of(o), block),
            // Сбой узла, настройки, ключа — прежний факт остаётся (в том числе метка отката сделки).
            Err(_) if prev.is_some() => continue,
            Err(err) => (State::Unchecked(err.message), None),
        };
        let fact = Fact {
            state: state.0,
            at: Utc::now(),
            block: state.1,
        };
        if !pool_pass::put(p.ctx.place.id, x, r, fact.clone()) {
            continue;
        }
        let level = match (&prev, &fact.state) {
            (_, State::Rejected { .. }) => Some(Level::Warn),
            (None, State::Passed) | (Some(_), _) => Some(Level::Info),
            (None, State::Unchecked(_)) => None,
        };
        if let Some(level) = level {
            let line = pool_pass::line(&w.name, Some(&fact));
            let msg = format!("{} {}: {line}", e.family.title, e.ticker);
            p.ctx.log(level, "dex.check", msg, None).await;
        }
    }
}
