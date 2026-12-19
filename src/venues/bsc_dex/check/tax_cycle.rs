//! Файл: venues/bsc_dex/check/tax_cycle.rs
//! Что делает: цикл проверки налогов монет (решение 30). До проверки монета «не проверена» (CoinCheck NotChecked —
//! торговли нет, но и не чёрный список). Монета проверяется, как только прочитаны ЕЁ пулы (pools/loading.rs, решение 61):
//! чужие недочитанные пулы её не держат. Сводка первого прохода — когда у всех монет, кроме тех, чьи пулы застряли (ждут
//! незаданную настройку), была первая проверка (tax_wait.rs; «пулы не читаются: N» — отдельным числом): одна
//! запись в журнал и событие CheckPass ядру (одно сводное уведомление, core/first_pass.rs).
//! Дальше — полный проход раз в tax.recheck_interval_s. Между проходами:
//! - «Перепроверить» — только переданные монеты (check/recheck.rs), кошельком строки «Пробы»; монета из отката продажи
//!   выхода (решения 247/248) — ещё и кошельком сделки (дополнение 10.11, check/tax_wallet.rs; t78 — его итог только
//!   для продажи этой сделки, check/deal_taxes.rs);
//! - «пул готов» — ждущие монеты, у которых появился достоверный пул или дочитались свои пулы; то же — на каждом шаге
//!   цикла (tax_wait::due_now): сигнал, пришедший во время проверки, теряется, а пулы от поиска по фабрикам и новые пулы
//!   приходят после первого прохода (живой бот 28.11.2026, base_dex) — ждущие, включая промежуточные, их не пропускают;
//!   подписка на «пул готов» взводится (enable) до проверки, как в quoter_cycle.rs, — сигнал во время проверки не теряется;
//! - ждущие из-за сбоя узла (429, нет связи — не вердикт) и ждущие глубокого пула, у которых глубина не считается
//!   (Deep::Unknown, Б3) — повтор через tax.retry_s (tax_wait::due_retry);
//! - ждущие «не задана настройка» — сразу при изменении настроек (settings_wait.rs), без перезапуска и без часа ожидания;
//! - ждущие разблокировки секретов (ключ кошелька проб, ключ узла — secrets_wait::KEY) — сразу при разблокировке (решение
//!   449, общее правило; раньше — только полным проходом tax.recheck_interval_s).
//!
//! Все запросы к узлу — в общем темпе node/pace.rs (bsc.node_http_rps): проход идёт ровно, а не залпом.
//! Кто вызывает: pools/market.rs (запуск при подписке).
//! Решение 401 (ревью t186, Н5): после каждой проверки монеты — в очередь pass (проба её пулов через исполнитель).
//! От чего зависит: check/tax_pass.rs, check/taxes.rs, check/recheck.rs, check/tax_wallet.rs, pools/listen.rs (Pools), pools/progress.rs.
//! Решение 333 (ревью Б2): «не проверена» в начале цикла — gateway/core_out_must.rs send_in_task (ждёт места, решение 362):
//! тем же путём этой же задачи, что и итоги проверки монеты, — итог не приходит ядру раньше «не проверена».
//! Решение 583: сводка хода пробы (check/tax_progress.rs), писатель и подъём фактов пробы с диска, их сроки (check/facts_*.rs).
//! Настройки: tax.recheck_interval_s, tax.retry_s (вся система), check.probe_usdt [bsc_dex]; check.progress_log_s,
//! check.facts_max_age_s [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use alloy_primitives::Address;

use crate::core::types::{Asset, CheckState, CoinCheck};
use crate::gateway::core_out_must::MustOut;
use crate::gateway::events::MarketEvent;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::secrets_wait;
use super::super::settings_wait;
use super::recheck::{By, Queue};
use super::tax_deep::{Deep, deep, has_deep};
use super::tax_pass::{self, Pass};
use super::tax_wait::{self, First};
use super::tax_wallet;
use super::taxes;

/// Цикл налогов. Принимает: окружение, монеты (адрес → тикер), USDT, очередь «Перепроверить». Работает постоянно.
pub async fn taxes(
    p: Pools,
    coins: HashMap<Address, String>,
    usdt: Address,
    (queue, pass_queue): (Queue, Queue),
) {
    // Решение 583 (C): сводка хода пробы раз в check.progress_log_s — пока жив этот цикл (check/tax_progress.rs).
    let _progress = super::tax_progress::start(&p);
    // Решение 583 (A): писатель фактов пробы на диск и подъём (у площадки рынка с check.facts_max_age_s) — до первого
    // прохода (check/facts_writer.rs, check/facts_restore.rs); без настройки — ничего не пишется и не поднимается.
    let _writer = super::facts_writer::start(&p);
    super::facts_restore::step(&p);
    super::facts_restore::restore(&p).await;
    let mut disk_sent = false;
    let mut age_seen = std::collections::HashSet::new();
    // Решение 563 (Н7): у вселенной — только токены отобранных кругов (pools/only.rs); у рынка — все.
    for (addr, ticker) in coins.iter().filter(|(a, _)| p.keeps_token(a)) {
        // Решение 159 (Тигран 05.11): цикл перезапускается при каждой пересподписке (смена списка монет — например,
        // площадку выключили и включили). Прежде он сбрасывал ВСЕ монеты в «не проверено» — у монеты в середине сделки
        // продажа падала «налоги ещё не проверены» (RWA 04.11 21:59, сделка в ручное управление). Известный итог (прошла
        // / не прошла) той же монеты по тому же адресу остаётся в памяти и действует, пока новая проверка его не заменит.
        let kept = p.checks.coin(addr).is_some_and(|c| {
            c.asset.contract == Some(*addr)
                && matches!(c.taxes, CheckState::Known(_) | CheckState::Failed { .. })
        });
        if kept {
            continue;
        }
        let c = CoinCheck {
            venue: p.ctx.venue(),
            asset: Asset {
                chain: super::asset_chain::of(&p.ctx),
                ticker: ticker.clone(),
                contract: Some(*addr),
            },
            taxes: CheckState::NotChecked,
            source: taxes::SOURCE.into(),
            checked_at: None,
            wait: Some("проверка ещё не начиналась: ждёт своих пулов".into()),
        };
        p.checks.set_coin(c.clone());
        // Решение 333, ревью Б2: «не проверена» — тем же путём, что итоги этой монеты (tax_pass.rs, taxes_util.rs —
        // `send().await` этой же задачи): ждёт места здесь же (итог не обгонит её; решение 362 — всегда, не теряется).
        MustOut::new(p.out.clone(), &p.ctx.settings, &p.ctx.journal)
            .send_in_task(MarketEvent::CoinCheck(c))
            .await;
    }
    let all: Vec<(Address, String)> = coins.into_iter().collect();
    let mut seen = HashSet::new();
    // Сводка первого прохода — когда у всех монет, кроме ждущих своих пулов, была первая проверка (tax_wait.rs).
    let mut sum = First::new(all.iter().map(|(a, _)| *a));
    // Изменение настроек — ждущие «не задана настройка» проверяются сразу (tax_wait::due_config).
    let mut changes = settings_wait::watch(&p.ctx);
    // Решение 449 (общее правило): номер изменения секретов на старте цикла — монеты, ждавшие разблокировки
    // (secrets_wait::KEY в именах ожидания), проверяются сразу при разблокировке.
    let mut secrets = secrets_wait::now();
    // Имена незаданных настроек ждущих монет (из ошибки хранилища) — по ним due_config.
    let mut cfg: HashMap<Address, Vec<String>> = HashMap::new();
    // Дополнение 10.11 к 247/252: монеты на перепроверке кошельком сделки → его счёт и id сделки (до итога проверки).
    let mut acc: HashMap<Address, By> = HashMap::new();
    // «Пул готов» — подписка взведена (enable) ДО проверки, как в check/quoter_cycle.rs: сигнал (notify_waiters), пришедший
    // во время проверки монет, не теряется — select ниже его увидит; сработала — взводится заново сразу.
    let ready = p.signals.ready.notified();
    tokio::pin!(ready);
    ready.as_mut().enable();
    loop {
        let was_sent = sum.sent;
        let pass = tax_pass::check(&p, &all, usdt, &mut seen, &sum.left, &acc).await;
        // Решение 583 (B, Н7): посещённые монеты с новым пулом яруса 0 — в «Перепроверить», не ждут полного прохода.
        queue.add(&pass.again);
        // Решение 401 (ревью t186, Н5): налоги проверены — проба пулов этих монет через исполнитель (только неустоявшиеся
        // итоги, check/pass_cycle.rs woken).
        pass_queue.add(&all.iter().map(|(a, _)| *a).collect::<Vec<_>>());
        tax_wallet::settle(&mut acc, &pass.deal_done);
        settle(&p, &pass, &mut sum).await;
        cfg.extend(pass.config_names.iter().cloned());
        // Полный проход после первого — своя строка журнала (первый — сводкой в settle).
        if was_sent {
            let msg = format!(
                "Проверка налогов: прошло {}, не прошло {}, ждут (нет пула, сбой узла) {}, не задана настройка {}, пулы ещё загружаются {}",
                pass.ok, pass.failed, pass.no_pool, pass.config, pass.loading
            );
            p.ctx.log(Level::Info, "dex.check", msg, None).await;
        }
        // Не задана — цикл ждёт настройку и продолжает сам (settings_wait.rs), а не останавливается навсегда.
        let read = || {
            let s = p
                .ctx
                .settings
                .integer("tax.recheck_interval_s", At::default());
            s.map(Duration::from_secs)
        };
        let Some(interval) =
            settings_wait::until_ok(&p.ctx, "Цикл налогов", "dex.check", read).await
        else {
            return;
        };
        let next = tokio::time::Instant::now() + interval;
        let mut waiting = pass.waiting;
        // t78: проверка кошельком сделки ждёт (сбой узла) — повтор, даже если общая дала итог.
        tax_wallet::wait_more(&mut waiting, &pass.deal_done, &all);
        loop {
            // Б3 (арбитр 28.11.2026): глубина пула не считается (Deep::Unknown) — помеха, как сбой узла: повтор через
            // tax.retry_s, а не полный проход.
            let unknown = |a: Address| deep(&p, &a) == Deep::Unknown;
            let node_wait = !tax_wait::due_retry(&waiting, unknown).is_empty();
            let retry = if node_wait {
                secs(&p, "tax.retry_s").await
            } else {
                None
            };
            // Свои пулы дочитались или появился глубокий пул, пока шла прошлая проверка (сигнал «пул готов» пришёл без
            // ждущего и потерян — notify_waiters) — сразу. Живой бот 28.11.2026 (base_dex): пулы от поиска по фабрикам
            // дочитывались во время проверки, промежуточные WETH и cbBTC в Why::NoPool ждали до ручного «Перепроверить».
            // С2: первый проход справочника мог окончиться без новой проверки (поиск по фабрикам ничего не нашёл) —
            // сводка первого прохода не ждёт следующего итога монеты.
            settle(&p, &Pass::default(), &mut sum).await;
            // Решение 583 (A, Б2, Б3): поздние Disk-факты; истёкшие — в «Перепроверить» сразу (ярус 0); после первого
            // прохода — все монеты с Disk-фактами (check/facts_restore.rs step); сон — до ближайшего срока.
            let until = disk_step(&p, &queue, sum.sent, &mut disk_sent).await;
            // Решение 583 (B, требование судьи 19.12): монета, дошедшая до запаса срока tax.max_age_s, — в «Перепроверить»
            // сразу, не ждёт полного прохода; сон — и до ближайшего такого (check/tax_age_due.rs).
            let (aged, age_until) = super::tax_age_due::step(&p, &all, &mut age_seen);
            queue.add(&aged);
            let until = match (until, age_until) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let pending = |a: Address| p.loading.pending(&p, a);
            let mut now = tax_wait::due_now(&waiting, pending, |a| has_deep(&p, &a));
            // Отметка «отстают» уже снята — ждавшие её сразу (сигнал мог прийти до постановки в ожидание).
            now.extend(tax_wait::due_lag(&waiting, p.lag.busy()));
            let list: Vec<(Address, String)> = if !now.is_empty() {
                now
            } else {
                tokio::select! {
                    _ = tokio::time::sleep_until(next) => break,
                    _ = queue.notified() => {
                        // Счёт сделки у монет после отката продажи выхода — проверка его кошельком (tax_wallet.rs).
                        let (coins, _, by) = queue.take_all();
                        acc.extend(by);
                        all.iter().filter(|(a, _)| coins.contains(a)).cloned().collect()
                    }
                    // «Пул готов»: свои пулы прочитаны или появился достоверный пул — проверка сразу (решение 63).
                    _ = &mut ready => {
                        ready.set(p.signals.ready.notified());
                        ready.as_mut().enable();
                        let mut list = tax_wait::due(&waiting, true, pending, |a| has_deep(&p, &a));
                        list.extend(tax_wait::due_lag(&waiting, p.lag.busy()));
                        list
                    }
                    // Настройку задали на лету — ждавшие её монеты проверяются сразу, а не через час (живой бот 26.10:
                    // 313 монет висели «не задана dex.depth_band_pct» после того, как её задали).
                    Some(c) = changes.next() => {
                        let changed = settings_wait::drain(c, &mut changes);
                        tax_wait::due_config(&waiting, &cfg, &changed)
                    }
                    // Секреты разблокировали или изменили — ждавшие их монеты сразу (решение 449, общее правило).
                    changed = secrets_wait::next(&mut secrets) => tax_wait::due_config(&waiting, &cfg, &changed),
                    _ = sleep_opt(retry) => tax_wait::due_retry(&waiting, unknown),
                    _ = sleep_opt(until) => Vec::new(),
                }
            };
            if list.is_empty() {
                continue;
            }
            let again = tax_pass::check(&p, &list, usdt, &mut seen, &sum.left, &acc).await;
            queue.add(&again.again);
            pass_queue.add(&list.iter().map(|(a, _)| *a).collect::<Vec<_>>());
            tax_wallet::settle(&mut acc, &again.deal_done);
            settle(&p, &again, &mut sum).await;
            cfg.extend(again.config_names.iter().cloned());
            waiting.retain(|(a, _, _)| !list.iter().any(|(r, _)| r == a));
            waiting.extend(again.waiting);
            tax_wallet::wait_more(&mut waiting, &again.deal_done, &list);
        }
    }
}

/// Пауза из настройки системы (секунды). None — не задана: запись в журнал (одна на причину). Ошибок нет.
async fn secs(p: &Pools, name: &str) -> Option<Duration> {
    match p.ctx.settings.integer(name, At::default()) {
        Ok(s) => Some(Duration::from_secs(s)),
        Err(e) => {
            let msg = format!("Цикл налогов: {}", e.message);
            p.signals.once(&p.ctx, Level::Error, "dex.check", msg).await;
            None
        }
    }
}

/// Решение 583 (A): шаг фактов с диска — поздние, истёкшие (в очередь один раз), после первого прохода — все монеты с
/// Disk-фактами (один раз). Возвращает: сколько спать до ближайшего срока. Ошибок нет.
async fn disk_step(p: &Pools, queue: &Queue, first_done: bool, sent: &mut bool) -> Option<Duration> {
    super::facts_restore::late(p).await;
    let (expired, until) = super::facts_restore::step(p);
    let fresh: Vec<Address> = {
        let mut q = p.checks.facts().queued.lock().unwrap_or_else(|x| x.into_inner());
        expired.into_iter().filter(|a| q.insert(*a)).collect()
    };
    queue.add(&fresh);
    if first_done && !*sent {
        *sent = true;
        let coin_of = |r: &crate::core::types::PoolRef| p.reg.get(r).map(|e| e.coin);
        queue.add(&super::facts_use::scan(&p.checks, coin_of).0);
    }
    until.map(|t| (t - chrono::Utc::now()).to_std().unwrap_or_default())
}

/// Сон на заданное время; None — никогда не просыпается. Ошибок нет.
async fn sleep_opt(d: Option<Duration>) {
    match d {
        Some(d) => tokio::time::sleep(d).await,
        None => std::future::pending().await,
    }
}

/// Учитывает проход в сводке первого прохода; пора — одна сводка в журнал и CheckPass ядру (core/first_pass.rs — одно
/// сводное уведомление). Ошибок нет.
async fn settle(p: &Pools, pass: &Pass, sum: &mut First) {
    // С2: не раньше конца первого прохода справочника подписки (directory/boot.rs).
    let ready = super::super::directory::boot::complete(&p.ctx);
    let Some([ok, failed, waiting, not_configured, loading]) =
        sum.tally_when(pass, |a| p.loading.stuck_only(p, a), ready)
    else {
        return;
    };
    let msg = format!(
        "Проверка налогов (первый проход): прошло {ok}, не прошло {failed}, ждут (нет пула, сбой узла) {waiting}, не задана настройка {not_configured}, пулы не читаются (ждут настройку) {loading}"
    );
    p.ctx.log(Level::Info, "dex.check", msg, None).await;
    let venue = p.ctx.venue();
    let ev = MarketEvent::CheckPass {
        venue,
        ok,
        failed,
        waiting,
        not_configured,
        loading,
    };
    let _ = p.out.send(ev).await;
}
