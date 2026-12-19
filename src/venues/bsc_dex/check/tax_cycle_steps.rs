//! Файл: venues/bsc_dex/check/tax_cycle_steps.rs
//! Что делает: части цикла налогов (check/tax_cycle.rs) — вынесено без изменений логики (решение 583, критика реализации
//! В3: старые большие файлы — нетто не больше прежнего): пауза из настройки (secs), сон по выбору (sleep_opt), сводка
//! первого прохода (settle); и шаги решения 583 (Steps):
//! - start: сводка хода пробы (C, check/tax_progress.rs), писатель фактов на диск и их подъём до первого прохода (A,
//!   check/facts_writer.rs, check/facts_restore.rs) — пока жив цикл;
//! - step: поздние Disk-факты, истёкшие — в «Перепроверить» (один раз до свежей пробы, М4), после первого прохода — все
//!   монеты с Disk-фактами; монеты «на сроке» по запасу (B2, check/tax_age_due.rs) — в «Перепроверить» сразу; сон — до
//!   ближайшего срока.
//!
//! Кто вызывает: check/tax_cycle.rs.
//! От чего зависит: check/tax_progress.rs, check/facts_*.rs, check/tax_age_due.rs, check/recheck.rs, check/tax_wait.rs,
//! directory/boot.rs, gateway/events.rs.
//! Настройки: через вызываемые — check.progress_log_s, check.facts_max_age_s, check.recheck_reserve_k, tax.max_age_s,
//! tax.retry_s.

use std::collections::HashSet;
use std::time::Duration;

use alloy_primitives::Address;

use crate::gateway::events::MarketEvent;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::recheck::Queue;
use super::tax_pass::Pass;
use super::tax_wait::First;

/// Шаги решения 583 цикла налогов (см. шапку).
pub struct Steps {
    _progress: super::tax_progress::Guard,
    _writer: super::facts_writer::Guard,
    disk_sent: bool,
    age_seen: HashSet<(Address, i64)>,
}

impl Steps {
    /// Запуск: сводка хода, писатель, подъём фактов с диска (без настройки — ничего). Ошибок нет.
    pub async fn start(p: &Pools) -> Steps {
        let (_progress, _writer) = (super::tax_progress::start(p), super::facts_writer::start(p));
        super::facts_restore::step(p);
        super::facts_restore::restore(p).await;
        Steps { _progress, _writer, disk_sent: false, age_seen: HashSet::new() }
    }

    /// Шаг цикла (см. шапку). Принимает: окружение, «Перепроверить», кончился ли первый проход, монеты. Возвращает: сколько
    /// спать до ближайшего срока. Ошибок нет.
    pub async fn step(&mut self, p: &Pools, queue: &Queue, first_done: bool, all: &[(Address, String)]) -> Option<Duration> {
        super::facts_restore::late(p).await;
        let (expired, until) = super::facts_restore::step(p);
        let fresh: Vec<Address> = {
            let mut q = p.checks.facts().queued.lock().unwrap_or_else(|x| x.into_inner());
            expired.into_iter().filter(|a| q.insert(*a)).collect()
        };
        queue.add(&fresh);
        if first_done && !self.disk_sent {
            self.disk_sent = true;
            let coin_of = |r: &crate::core::types::PoolRef| p.reg.get(r).map(|e| e.coin);
            queue.add(&super::facts_use::scan(&p.checks, coin_of).0);
        }
        let (aged, age_until) = super::tax_age_due::step(p, all, &mut self.age_seen);
        queue.add(&aged);
        let until = until.map(|t| (t - chrono::Utc::now()).to_std().unwrap_or_default());
        match (until, age_until) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Пауза из настройки системы (секунды). None — не задана: запись в журнал (одна на причину). Ошибок нет.
pub async fn secs(p: &Pools, name: &str) -> Option<Duration> {
    match p.ctx.settings.integer(name, At::default()) {
        Ok(s) => Some(Duration::from_secs(s)),
        Err(e) => {
            let msg = format!("Цикл налогов: {}", e.message);
            p.signals.once(&p.ctx, Level::Error, "dex.check", msg).await;
            None
        }
    }
}

/// Сон на заданное время; None — никогда не просыпается. Ошибок нет.
pub async fn sleep_opt(d: Option<Duration>) {
    match d {
        Some(d) => tokio::time::sleep(d).await,
        None => std::future::pending().await,
    }
}

/// Учитывает проход в сводке первого прохода; пора — одна сводка в журнал и CheckPass ядру (core/first_pass.rs — одно
/// сводное уведомление). Ошибок нет.
pub async fn settle(p: &Pools, pass: &Pass, sum: &mut First) {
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
