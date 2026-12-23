//! Файл: venues/bsc_dex/check/quoter_cycle.rs
//! Что делает: цикл сверки локальной математики пулов с квотером своей DEX (каждые dex.quoter_check_s и по кнопке
//! «Перепроверить»). Решение 261: сверка — на ОДНОМ блоке (check/quoter_block.rs, check/quoter_compare.rs), сумма
//! стороны — min(наш максимум money.max_per_trade_usd, ликвидность стороны) (check/quoter_amount.rs); расхождение
//! больше dex.quoter_max_diff_pct — сторона на ПАУЗЕ (исключена из котировок и сделок) до сверки, прошедшей на одном
//! блоке; уход на паузу и снятие — алерт Telegram по одному на событие (check/quoter_pause.rs); блок не определён —
//! «не сверено (блок)», итог стороны прежний (не исключается и не паузится).
//! «Перепроверить» — только пулы переданных монет, «новые пулы» — пулы без итога (check/recheck.rs).
//! Порядок: достоверность → ликвидность не ниже dex.min_pool_liquidity_usd (мелкие пулы не сверяются и не пишутся в
//! журнал вовсе) → пустой пул / не хватает ликвидности на сумму (quote/emptiness.rs, quote/quoter_revert.rs — честная
//! причина, не «сбой квотера») → крючок → квотер. Пустой пул, получивший ликвидность (событие), сверяется сразу
//! (pools/progress.rs, refill).
//! Стороны пула — независимо (решение 73): покупка и продажа сверяются каждая своей пробой, когда сторона глубокая
//! (quote/select.rs deep_side); мелкая сторона — без итога, итог другой стороны от этого не меняется; котировка и
//! сделка берут сторону, только если прошла её сверка (check/quoter_sides.rs).
//! Сверяются все пулы, и с крючком тоже: у пула с крючком B/C локальный выход берётся за вычетом измеренного
//! влияния крючка на сторону (check/hooks_probe.rs); у такого пула сумма сверки — прежняя check.probe_usdt USDT (влияние
//! крючка измерено на ней, решение 261), у продажи — монеты на эту сумму по цене пула.
//! Порядок в проходе (задача settle-base-quoter, 29.11.2026) — check/quoter_order.rs: стороны без итога раньше
//! перепроверки, глубже — раньше; пул, ставший готовым во время полного прохода, сверяется сразу, не после прохода.
//! Пул сверяется сразу, как только стал достоверным (прочитан при старте, перечитан, принят новым) и циклом ещё не
//! сверен (check/fresh.rs, сигнал «пул готов»), — не ждёт dex.quoter_check_s (решение 65).
//! Журнал: первый проход — одна сводка (прошли, исключены, частые причины), когда ни один пул не читается и все
//! прочитанные сверены (застрявшие из-за незаданной настройки не держат, решение 63); дальше — запись только при смене
//! состояния пула (прошла ↔ не прошла, сменилась причина; цифры в причине не в счёт — progress::reason_key).
//! Решение 449 (общее правило): сторона, не сверенная из-за закрытых секретов (ключ узла {key}; имя ожидания
//! secrets_wait::KEY), сверяется сразу при разблокировке, а не через dex.quoter_check_s.
//! Решение 273: перед проходом — комиссия и ограничения пулов Solidly с источником из настроек (pools/solidly_refresh.rs).
//! Задача settle-base-verify: пачка (dex.quoter_parallel) — одна голова H и одно доказательство памяти eth_getLogs
//! (check/quoter_batch.rs), доказанные пулы сверяются по памяти (check/quoter_one.rs); запросы цикла — классом Verify
//! очереди узла при заданной bsc.node_verify_share_pct (node/pace.rs verify_class; ниже всего фона, со своей долей —
//! чтения сессий пачек сверка больше не задерживает), не задана — Background, как раньше.
//! Кто вызывает: pools/market.rs.
//! От чего зависит: check/quoter_one.rs (сверка одного пула), check/quoter_side.rs (side_ready), check/fresh.rs,
//! check/state.rs, check/quoter_tally.rs (сводка), check/quoter_order.rs (порядок), check/quoter_noblock.rs, pools/listen.rs (Pools), pools/progress.rs.
//! Настройки: dex.quoter_parallel (сколько пулов сверять одновременно, необязательная), dex.quoter_check_s, dex.quoter_max_diff_pct, dex.min_pool_liquidity_usd, check.probe_usdt [bsc_dex],
//! money.max_per_trade_usd (через check/quoter_amount.rs).
//!
//! «Сверка: периодически и перед сделкой — квотер; расхождение выше порога → стоп по пулу» —
//! research/flow/bsc_dex.md, схема адаптера п. 6.

use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::join_all;

use crate::core::types::PoolRef;
use crate::gateway::urgency;

use super::super::node::pace;
use super::super::pools::index_watch;
use super::super::pools::listen::Pools;
use super::super::secrets_wait;
use super::super::settings_wait;
use super::fresh::Fresh;
use super::quoter_batch::{self, Span};
use super::quoter_noblock::Retry;
/// Сверка одного пула (check/quoter_one.rs) — прежний путь `quoter_cycle::one` сохранён для вызывающих.
pub use super::quoter_one::one;
use super::quoter_one::run_one;
use super::quoter_order;
use super::quoter_tally::Tally;
use super::quoter_verify::HOOK_WAIT;
use super::recheck::Queue;

/// Цикл сверки с квотером (см. шапку). Ошибок нет: сбой — причина в итоге пула.
pub async fn run(p: Pools, queue: Queue) {
    // Решение 581 (Г3): отметки паузы сторон до перезапуска — посев без повтора алерта (check/quoter_known.rs).
    super::quoter_known::load(&p).await;
    let mut fresh = Fresh::default();
    // Стороны без итога после «не сверено (блок)» — повтор по сигналу только на новых данных (check/quoter_noblock.rs).
    let mut nb = Retry::default();
    // Итоги первого прохода — до сводки (когда ни один пул не читается и все прочитанные сверены, решение 65).
    let mut first = Some(Tally::default());
    let mut full = false;
    // Изменение настроек — повтор сверки сторон с причиной «не задана настройка» (settings_wait.rs).
    let mut changes = settings_wait::watch(&p.ctx);
    // Решение 449 (общее правило): стороны, ждавшие разблокировки секретов (secrets_wait::KEY), — сразу при ней.
    let mut secrets = secrets_wait::now();
    // Отказанный узлом размах eth_getLogs доказательства пачки (check/quoter_batch.rs Span).
    let mut span = Span::default();
    loop {
        // Своя комиссия пар V2 (dex.v2_fee_source = pool) — заново с пары перед сверкой (pools/index_watch.rs).
        // Решение 560: комиссию пары, найденную по роутеру (источник fixed), этот проход не стирает.
        index_watch::refresh_fees(&p).await;
        // Решение 273: комиссия и ограничения обмена пулов Solidly с источником из настроек — заново (без события).
        super::super::pools::solidly_refresh::refresh(&p).await;
        // Полный проход — раз в dex.quoter_check_s; при старте все пулы и так новые для цикла.
        // Порядок — check/quoter_order.rs: никогда не сверенные стороны раньше перепроверки, глубже — раньше. Пул, ставший
        // готовым во время прохода (сигнал «пул готов»), сверяется до следующего пула прохода, а не после всего прохода.
        if full {
            span.reset();
            let mut ready = Box::pin(p.signals.ready.notified());
            ready.as_mut().enable();
            let all = quoter_order::order(&p, p.keep_refs(p.reg.refs())); // решение 563 (Н7): у рынка — все
            for chunk in all.chunks(parallel(&p)) {
                if ready.as_mut().now_or_never().is_some() {
                    ready = Box::pin(p.signals.ready.notified());
                    ready.as_mut().enable();
                    due_now(&p, &mut fresh, &mut nb, &mut first, &mut span).await;
                }
                batch(&p, chunk, &mut fresh, &mut nb, &mut first, &mut span).await;
            }
        }
        full = true;
        // Не задана — сверка ждёт настройку и продолжает сама (settings_wait.rs), а не останавливается навсегда.
        let read = || p.ctx.int("dex.quoter_check_s").map(Duration::from_secs);
        let Some(d) =
            settings_wait::until_ok(&p.ctx, "Сверка с квотером", "dex.quoter", read).await
        else {
            return;
        };
        let until = tokio::time::Instant::now() + d;
        loop {
            // Подписка на «пул готов» — до прохода по новым пулам: сигнал во время прохода не теряется.
            let ready = p.signals.ready.notified();
            tokio::pin!(ready);
            ready.as_mut().enable();
            // То же для «пул снова не пуст» (pools/progress.rs refilled — notify_waiters: сигнал без ждущей подписки
            // теряется, пул ждал бы полного прохода dex.quoter_check_s).
            let refill = p.signals.refill.notified();
            tokio::pin!(refill);
            refill.as_mut().enable();
            // Повтор по сигналу: ждали крючка — он измерен; сторона без итога стала глубокой (решение 73: иначе она ждала
            // бы полного прохода dex.quoter_check_s).
            due_now(&p, &mut fresh, &mut nb, &mut first, &mut span).await;
            if first.is_some() && fresh.settled(&p) {
                first.take().unwrap_or_default().summary(&p).await;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                _ = &mut ready => {}
                _ = queue.notified() => {
                    // «Перепроверить» — только пулы переданных монет; «новые пулы» — пулы без итога (check/recheck.rs).
                    let (coins, new_pools) = queue.take();
                    for r in p.keep_refs(p.reg.refs()) {
                        let Some(e) = p.reg.entry(&r) else { continue };
                        if coins.contains(&e.coin) || (new_pools && p.checks.pool(&r).quoter.none()) {
                            fresh.check(&r, checked(&p, &r, &mut nb, &mut first)).await;
                        }
                    }
                }
                _ = &mut refill => {
                    for r in p.signals.take_refilled() {
                        checked(&p, &r, &mut nb, &mut first).await;
                    }
                }
                // Настройку задали на лету — стороны, ждавшие её, сверяются сразу, а не через dex.quoter_check_s.
                Some(c) = changes.next() => {
                    // Пачка изменений — один проход; только стороны, ждущие именно изменённой настройки.
                    let changed = settings_wait::drain(c, &mut changes);
                    waiting(&p, &mut fresh, &mut nb, &mut first, &changed).await;
                }
                // Секреты разблокировали или изменили — стороны, ждавшие их, сразу (решение 449, общее правило).
                changed = secrets_wait::next(&mut secrets) => {
                    waiting(&p, &mut fresh, &mut nb, &mut first, &changed).await;
                }
            }
        }
    }
}

/// Что делает: сверка сторон, ждущих одного из `changed` (имена изменённых настроек или secrets_wait::KEY), через
/// checked (учёт «не сверено (блок)», check/quoter_noblock.rs). Принимает: пулы, отметки цикла, повтор noblock, сводку
/// первого прохода, имена. Ошибок нет.
async fn waiting(
    p: &Pools,
    fresh: &mut Fresh,
    nb: &mut Retry,
    first: &mut Option<Tally>,
    changed: &std::collections::HashSet<String>,
) {
    for r in p.keep_refs(p.reg.refs()) {
        if p.checks.pool(&r).quoter.waits_for(changed) {
            fresh.check(&r, checked(p, &r, nb, first)).await;
        }
    }
}

/// Пулы, которые надо сверить сейчас (check/fresh.rs due: ещё не сверенные циклом; ждали крючка — он измерен;
/// сторона без итога стала глубокой — решение 73), в порядке check/quoter_order.rs. Ошибок нет.
/// Сторона без итога после «не сверено (блок)» — только на новых данных; пропущенный пул — сразу (check/quoter_noblock.rs).
async fn due_now(
    p: &Pools,
    fresh: &mut Fresh,
    nb: &mut Retry,
    first: &mut Option<Tally>,
    span: &mut Span,
) {
    let due = fresh.due(p, |r| {
        nb.missed(r)
            || hook_measured(p, r)
            || (!nb.waits(p, r) && super::quoter_side::side_ready_memo(p, r, Some(&nb.skip)))
    });
    let list = quoter_order::order(p, due);
    for chunk in list.chunks(parallel(p)) {
        batch(p, chunk, fresh, nb, first, span).await;
    }
}

/// Сколько пулов сверять одновременно (dex.quoter_parallel, задача settle-base-quoter2). Не задана, 0 или 1 — по
/// одному, как раньше. Ошибок нет.
fn parallel(p: &Pools) -> usize {
    p.ctx
        .int("dex.quoter_parallel")
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n > 1)
        .unwrap_or(1)
}

/// Сверка пачки разных пулов одновременно (check/quoter_one.rs run_one; пачка — не больше dex.quoter_parallel): запросы
/// к узлу идут классом pace::verify_class (Verify ниже фона со своей долей или Background, node/queue.rs) — пути сделки и
/// проверкам места отдаются раньше; одновременно ждут ответа узла, а не стоят друг за другом; голова и доказательство
/// памяти — одни на пачку (check/quoter_batch.rs). Принимает: пулы, пачку, отметки цикла, повторы, сводку, отказанный
/// размах логов. Итоги — в сводку первого прохода,
/// отметку «проверен» (check/fresh.rs) и повторы (check/quoter_noblock.rs) — после пачки, по порядку. Ошибок нет.
async fn batch(
    p: &Pools,
    chunk: &[PoolRef],
    fresh: &mut Fresh,
    nb: &mut Retry,
    first: &mut Option<Tally>,
    span: &mut Span,
) {
    let tally = first.is_some();
    // Задача settle-base-verify: класс очереди узла — Verify при заданной bsc.node_verify_share_pct (ниже фона, своя
    // доля), иначе Background, как раньше; голова и доказательство памяти — одни на пачку (check/quoter_batch.rs).
    let class = pace::verify_class(&p.ctx);
    // Будущее пачки — в куче (Box::pin): состояние цикла run не растёт на голову, логи и пачку run_one.
    let work = Box::pin(async {
        let b = quoter_batch::prepare(p, chunk, span).await;
        join_all(chunk.iter().map(|r| run_one(p, r, tally, b.as_ref()))).await
    });
    let res = urgency::scope(class, work).await;
    for (r, x) in chunk.iter().zip(res) {
        let done = x.is_some();
        if let (Some(t), Some(c)) = (first.as_mut(), x) {
            t.set(r, c);
        }
        if done {
            fresh.mark(r);
            nb.note(p, r);
        }
        nb.tried(r, done);
    }
}

/// Сверка пула (check/quoter_one.rs one) и учёт «не сверено (блок)» стороны без итога (check/quoter_noblock.rs).
/// Возвращает: как one. Ошибок нет.
async fn checked(p: &Pools, r: &PoolRef, nb: &mut Retry, first: &mut Option<Tally>) -> bool {
    // Задача settle-base-verify: тот же класс очереди узла, что у пачки (pace::verify_class).
    let done = urgency::scope(pace::verify_class(&p.ctx), Box::pin(one(p, r, first))).await;
    if done {
        nb.note(p, r);
    }
    // Не выполнилась (данные пулов отстают, пул недостоверен) — сверить по ближайшему сигналу (check/quoter_noblock.rs).
    nb.tried(r, done);
    done
}

/// Сверка ждала влияния крючка, а оно уже измерено (успешно или нет). Ошибок нет.
fn hook_measured(p: &Pools, r: &PoolRef) -> bool {
    let c = p.checks.pool_arc(r);
    c.quoter.any_err(|why| why == HOOK_WAIT) && c.hook.is_some()
}
