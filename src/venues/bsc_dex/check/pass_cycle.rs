//! Файл: venues/bsc_dex/check/pass_cycle.rs
//! Что делает: решение 401 (t186) — проба пулов менеджера через исполнитель кошельков. Ревью t186 (Н2): ОТДЕЛЬНАЯ задача
//! (pools/market.rs, класс Background очереди узла node/pace.rs — после сделок, проверок монет и крючков и котировок),
//! не внутри цикла крючков: обычные проверки крючков B/C пробы не ждут. Своего опроса нет:
//! - полный проход — через hooks.recheck_interval_s (та же настройка, что у цикла крючков) после конца прошлого; длина
//!   прохода — в журнал dex.check, смена настройки прерывает паузу (решение 617);
//! - решение 617: сменился код крючка — его пулы сразу, и внутри полного прохода (check/hook_news.rs);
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
//! Решение 617: и пул с нативной currency0 при dex.v4_native_exec = да — исполнителем v7. Проба одного пула — pass_pool.rs.
//! Итог — факт pool_pass.rs; журнал dex.check — при смене итога (первый итог — «проходит» и «отвергнут», «не проверено» —
//! молча). Котировка читает факт напрямую (снимок pool_pass::kind) при каждом расчёте — отдельного сигнала не нужно.
//! Сбой узла, настройки или ключа — прежний факт остаётся; прежнего нет — «не проверено» с причиной.
//! Нагрузка: за полный проход — пулов-кандидатов × кошельков с v3 × 2 eth_simulateV1 подряд, по одной (оценка — заметка
//! t186 и docs/TASKS.md); пока ни у одного кошелька нет v3 — ни одной пробы.
//! Кто вызывает: pools/market.rs (запуск при подписке). Рядом, той же задачей, — поиск пар «только свой роутер» (router_scan.rs).
//! От чего зависит: check/{pass_pool, pass_clock, hook_news, hook_watch, taxes_util, recheck}.rs, exec/executor/{pool_gate_native, pool_pass}.rs,
//! pools/listen.rs, settings_wait.rs, settings/accounts.
//! Настройки: hooks.recheck_interval_s (вся система); через pass_probe — check.probe_usdt, dex.quoter_max_diff_pct,
//! dex.deadline_s.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::Address;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;
use crate::settings::live::Watch;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::executor::pool_gate_native::probe_form;
use super::super::exec::executor::pool_pass::{self, State};
use super::pass_flash::Pair;
use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::settings_wait;
use super::fresh::Fresh;
use super::hook_news::{self, Cursor};
use super::pass_pool;
use super::recheck::Queue;
use super::taxes_util::Sources;

/// Настройка паузы между полными проходами.
const INTERVAL: &str = "hooks.recheck_interval_s";

/// Фоновая задача подписки: пробы пулов, рядом — поиск пар, пускающих только свой роутер (решение 625), и сверка кода
/// крючков (решение 617, hook_watch.rs). Ошибок нет.
pub async fn run(p: Pools, queue: Queue) {
    tokio::join!(probes(p.clone(), queue), super::router_scan::run(p.clone()), super::hook_watch::run(p));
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
    // Решение 617: смена кода крючка — его пулы пробуются сразу, и внутри полного прохода (hook_news.rs).
    let mut news = Cursor::new(p.ctx.place.id);
    let mut changes = p.ctx.watch(vec![INTERVAL.into()]);
    loop {
        full(&p, &mut fresh, &mut news).await;
        if p.out.is_closed() {
            return;
        }
        let read = || interval(&p.ctx);
        let Some(d) =
            settings_wait::until_ok(&p.ctx, "Проба пулов через исполнитель", "dex.check", read)
                .await
        else {
            return;
        };
        // Пауза — от конца прохода: передышка узлу; срок факта пула с крючком её учитывает (pass_clock.rs).
        let until = tokio::time::Instant::now() + d;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                // Решение 617: интервал сменили — прежняя пауза не досиживается, проход сразу.
                () = resized(&p.ctx, &mut changes, d) => break,
                hooks = news.next() => {
                    recoded(&p, &hooks).await;
                    if p.out.is_closed() {
                        return;
                    }
                }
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

/// Пауза между полными проходами (hooks.recheck_interval_s). Ошибки: не задана.
fn interval(ctx: &Ctx) -> GatewayResult<Duration> {
    ctx.settings.integer(INTERVAL, At::default()).map(Duration::from_secs)
}

/// Ждёт, пока интервал станет не `was` (сняли — прежний; отмена безопасна). Ошибок нет.
pub async fn resized(ctx: &Ctx, changes: &mut Watch, was: Duration) {
    while !interval(ctx).is_ok_and(|d| d != was) {
        if changes.next().await.is_none() {
            std::future::pending::<()>().await;
        }
    }
}

/// Полный проход: все пулы-кандидаты в порядке шапки; достоверные пулы реестра отмечаются пройденными (С1). Нет
/// исполнителей — отметок нет (пулы пробуются, как только исполнитель появится и придёт сигнал). Ошибок нет.
async fn full(p: &Pools, fresh: &mut Fresh, news: &mut Cursor) {
    let Some((xs, pairs)) = executors(p) else { return };
    for r in fresh.due(p, |_| false) {
        fresh.mark(&r);
    }
    let all = p.keep_refs(p.reg.refs()).into_iter().filter_map(|r| p.reg.entry(&r)); // решение 563 (Н7)
    let list = ordered(&p.ctx, &xs, all);
    let n = list.len();
    let pass = pass_pool::clock(p).begin();
    let sources = Sources::default();
    for r in list {
        recoded(p, &news.take()).await;
        one(p, &sources, &r, false, &pairs).await;
        if p.out.is_closed() {
            return;
        }
    }
    let s = pass.done().as_secs();
    if n == 0 {
        return;
    }
    let long = interval(&p.ctx).is_ok_and(|e| Duration::from_secs(s) > e);
    let tail = if long { " — дольше hooks.recheck_interval_s: срок факта пула с крючком растёт с проходом" } else { "" };
    let msg = format!("Проба пулов через исполнитель: полный проход, пулов {n}, {s} с{tail}");
    p.ctx.log(if long { Level::Warn } else { Level::Info }, "dex.check", msg, None).await;
}

/// Решение 617: код крючков сменился — их пулы сразу (факт уже не действует, закрыты). Ошибок нет.
async fn recoded(p: &Pools, hooks: &BTreeSet<Address>) {
    if hooks.is_empty() {
        return;
    }
    let Some((xs, pairs)) = executors(p) else { return };
    let list = hook_news::pools(p, hooks);
    each(p, ordered(&p.ctx, &xs, list.iter().filter_map(|r| p.reg.entry(r))), true, &pairs).await;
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
        &p.ctx,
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
        &p.ctx,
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
        one(p, &sources, &r, unsettled, pairs).await;
        if p.out.is_closed() {
            return;
        }
    }
}

/// Проба одного пула списка: запись реестра — свежая; недостоверный — пропуск. Ошибок нет.
async fn one(p: &Pools, sources: &Sources, r: &PoolRef, unsettled: bool, pairs: &[Pair]) {
    if let Some(e) = p.reg.get(r).filter(|e| e.valid) {
        pass_pool::run(p, sources, &e, unsettled, pairs).await;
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
/// записи реестра (без копий); окружение площадки DEX — первым аргументом (решение 435). Ошибок нет.
fn ordered(
    ctx: &Ctx,
    xs: &[Address],
    pools: impl Iterator<Item = Arc<Entry>>,
) -> Vec<PoolRef> {
    let mut list: Vec<(u8, PoolRef)> = pools
        .filter(|e| e.valid)
        .filter(|e| probe_form(ctx, e).is_some_and(|(k, _)| k.singleton()))
        .map(|e| {
            let rank = if marked(ctx.place.id, xs, &e.pool.reference) {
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
