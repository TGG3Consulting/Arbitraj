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
//! Пул сверяется сразу, как только стал достоверным (прочитан при старте, перечитан, принят новым) и циклом ещё не
//! сверен (check/fresh.rs, сигнал «пул готов»), — не ждёт dex.quoter_check_s (решение 65).
//! Журнал: первый проход — одна сводка (прошли, исключены, частые причины), когда ни один пул не читается и все
//! прочитанные сверены (застрявшие из-за незаданной настройки не держат, решение 63); дальше — запись только при смене
//! состояния пула (прошла ↔ не прошла, сменилась причина; цифры в причине не в счёт — progress::reason_key).
//! Решение 449 (общее правило): сторона, не сверенная из-за закрытых секретов (ключ узла {key}; имя ожидания
//! secrets_wait::KEY), сверяется сразу при разблокировке, а не через dex.quoter_check_s.
//! Решение 273: перед проходом — комиссия и ограничения пулов Solidly с источником из настроек (pools/solidly_refresh.rs).
//! Кто вызывает: pools/market.rs.
//! От чего зависит: check/quoter_one.rs (сверка одного пула), check/quoter_side.rs (side_ready), check/fresh.rs,
//! check/state.rs, check/quoter_tally.rs (сводка), pools/listen.rs (Pools), pools/progress.rs.
//! Настройки: dex.quoter_check_s, dex.quoter_max_diff_pct, dex.min_pool_liquidity_usd, check.probe_usdt [bsc_dex],
//! money.max_per_trade_usd (через check/quoter_amount.rs).
//!
//! «Сверка: периодически и перед сделкой — квотер; расхождение выше порога → стоп по пулу» —
//! research/flow/bsc_dex.md, схема адаптера п. 6.

use std::time::Duration;

use crate::core::types::PoolRef;

use super::super::pools::index_watch;
use super::super::pools::listen::Pools;
use super::super::secrets_wait;
use super::super::settings_wait;
use super::fresh::Fresh;
/// Сверка одного пула (check/quoter_one.rs) — прежний путь `quoter_cycle::one` сохранён для вызывающих.
pub use super::quoter_one::one;
use super::quoter_tally::Tally;
use super::quoter_verify::HOOK_WAIT;
use super::recheck::Queue;

/// Цикл сверки с квотером (см. шапку). Ошибок нет: сбой — причина в итоге пула.
pub async fn run(p: Pools, queue: Queue) {
    let mut fresh = Fresh::default();
    // Итоги первого прохода — до сводки (когда ни один пул не читается и все прочитанные сверены, решение 65).
    let mut first = Some(Tally::default());
    let mut full = false;
    // Изменение настроек — повтор сверки сторон с причиной «не задана настройка» (settings_wait.rs).
    let mut changes = settings_wait::watch(&p.ctx);
    // Решение 449 (общее правило): стороны, ждавшие разблокировки секретов (secrets_wait::KEY), — сразу при ней.
    let mut secrets = secrets_wait::now();
    loop {
        // Своя комиссия пар V2 (dex.v2_fee_source = pool) — заново с пары перед сверкой (pools/index_watch.rs).
        index_watch::refresh_fees(&p).await;
        // Решение 273: комиссия и ограничения обмена пулов Solidly с источником из настроек — заново (без события).
        super::super::pools::solidly_refresh::refresh(&p).await;
        // Полный проход — раз в dex.quoter_check_s; при старте все пулы и так новые для цикла.
        if full {
            for r in p.reg.refs() {
                fresh.check(&r, one(&p, &r, &mut first)).await;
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
            for r in fresh.due(&p, |r| {
                hook_measured(&p, r) || super::quoter_side::side_ready(&p, r)
            }) {
                fresh.check(&r, one(&p, &r, &mut first)).await;
            }
            if first.is_some() && fresh.settled(&p) {
                first.take().unwrap_or_default().summary(&p).await;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                _ = &mut ready => {}
                _ = queue.notified() => {
                    // «Перепроверить» — только пулы переданных монет; «новые пулы» — пулы без итога (check/recheck.rs).
                    let (coins, new_pools) = queue.take();
                    for r in p.reg.refs() {
                        let Some(e) = p.reg.get(&r) else { continue };
                        if coins.contains(&e.coin) || (new_pools && p.checks.pool(&r).quoter.none()) {
                            fresh.check(&r, one(&p, &r, &mut first)).await;
                        }
                    }
                }
                _ = &mut refill => {
                    for r in p.signals.take_refilled() {
                        one(&p, &r, &mut first).await;
                    }
                }
                // Настройку задали на лету — стороны, ждавшие её, сверяются сразу, а не через dex.quoter_check_s.
                Some(c) = changes.next() => {
                    // Пачка изменений — один проход; только стороны, ждущие именно изменённой настройки.
                    let changed = settings_wait::drain(c, &mut changes);
                    waiting(&p, &mut fresh, &mut first, &changed).await;
                }
                // Секреты разблокировали или изменили — стороны, ждавшие их, сразу (решение 449, общее правило).
                changed = secrets_wait::next(&mut secrets) => {
                    waiting(&p, &mut fresh, &mut first, &changed).await;
                }
            }
        }
    }
}

/// Что делает: сверка сторон, ждущих одного из `changed` (имена изменённых настроек или secrets_wait::KEY). Принимает:
/// пулы, отметки цикла, сводку первого прохода, имена. Ошибок нет.
async fn waiting(
    p: &Pools,
    fresh: &mut Fresh,
    first: &mut Option<Tally>,
    changed: &std::collections::HashSet<String>,
) {
    for r in p.reg.refs() {
        if p.checks.pool(&r).quoter.waits_for(changed) {
            fresh.check(&r, one(p, &r, first)).await;
        }
    }
}

/// Сверка ждала влияния крючка, а оно уже измерено (успешно или нет). Ошибок нет.
fn hook_measured(p: &Pools, r: &PoolRef) -> bool {
    let c = p.checks.pool(r);
    c.quoter.any_err(|why| why == HOOK_WAIT) && c.hook.is_some()
}
