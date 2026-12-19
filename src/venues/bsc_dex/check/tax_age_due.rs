//! Файл: venues/bsc_dex/check/tax_age_due.rs
//! Что делает: решение 583 (часть B, требование судьи 19.12 по живому факту 8792 15:23): перепроверка налогов по ВОЗРАСТУ
//! замера. Первый проход после перезапуска 12:16 кончился в 14:38:44 (544 монеты, ≈ 15,7 с на монету) — монеты,
//! измеренные в его начале, стали старше tax.max_age_s (7200 с), раньше чем до них дошла перепроверка: все кандидаты
//! CEX ↔ DEX отказаны ядром (core/tax_age.rs). Теперь:
//! - порядок прохода внутри яруса — самый старый checked_at первым (нет замера — первее всех; check/probe_want.rs);
//! - монета, которой до tax.max_age_s осталось меньше запаса, — ярус 0 (вместе с «ждёт» отбора кругов и отказами графа);
//!   во время прохода уже пройденная монета, дошедшая до запаса, пробуется сразу (не ждёт конца прохода) — один раз на
//!   свой checked_at; между проходами — цикл налогов ставит её в «Перепроверить» и спит до ближайшего запаса (step).
//!
//! Запас = tax.recheck_interval_s: монета старше tax.max_age_s − tax.recheck_interval_s не доживёт до следующего полного
//! прохода (он через tax.recheck_interval_s), значит ждать его нельзя; своей настройки не заводим — оба числа уже задают
//! этот срок (при 7200 / 3600 перепроверка — с возраста 3600 с). Пороги tax.* и путь сделки не меняются.
//! Предел: если узел не успевает (N монет × время пробы > tax.max_age_s), измеренные монеты держатся свежими, а новые ждут
//! (docs/TASKS.md 583-B2); раньше истекали все.
//! Кто вызывает: check/probe_want.rs (Order), check/tax_cycle.rs (step), check/tax_progress.rs (tally).
//! От чего зависит: check/state.rs (checked_at монеты), settings.
//! Настройки: tax.max_age_s, tax.recheck_interval_s (вся система); не задана любая — порядок по возрасту остаётся, ярус 0
//! по сроку и перепроверка по сроку выключены.

use std::collections::HashSet;
use std::time::Duration;

use alloy_primitives::Address;
use chrono::{DateTime, Utc};

use crate::core::types::CheckState;
use crate::settings::read::At;

use super::super::ctx::Ctx;
use super::super::pools::listen::Pools;
use super::state::Checks;

/// Срок замера и запас, секунды.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_age: i64,
    pub reserve: i64,
}

impl Limits {
    /// Пора ли перепроверять замер `at` в момент `now` (до срока меньше запаса). Ошибок нет.
    pub fn due(&self, at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        (now - at).num_seconds() >= self.max_age - self.reserve
    }
}

/// Срок и запас из настроек (tax.max_age_s, tax.recheck_interval_s); не задана любая — None. Ошибок нет.
pub fn limits(ctx: &Ctx) -> Option<Limits> {
    let get = |n: &str| ctx.settings.integer(n, At::default()).ok().map(|v| v as i64);
    Some(Limits { max_age: get("tax.max_age_s")?, reserve: get("tax.recheck_interval_s")? })
}

/// Время замера монеты, если итог — «налоги известны» (то, что проверяет ядро, core/tax_age.rs). Ошибок нет.
pub fn checked(checks: &Checks, a: &Address) -> Option<DateTime<Utc>> {
    let c = checks.coin(a)?;
    matches!(c.taxes, CheckState::Known(_) | CheckState::OneShare(_)).then_some(c.checked_at).flatten()
}

/// Ранг порядка: самый старый замер первым, нет замера — первее всех. Ошибок нет.
pub fn rank(at: Option<DateTime<Utc>>) -> i64 {
    at.map_or(i64::MIN, |t| t.timestamp())
}

/// Шаг цикла налогов между проходами: монеты списка, дошедшие до запаса (один раз на свой checked_at, `seen`), и сколько
/// спать до ближайшей. Принимает: окружение, монеты, память. Ошибок нет: настроек нет — пусто.
pub fn step(p: &Pools, all: &[(Address, String)], seen: &mut HashSet<(Address, i64)>) -> (Vec<Address>, Option<Duration>) {
    let Some(l) = limits(&p.ctx) else { return (Vec::new(), None) };
    let now = Utc::now();
    let (mut due, mut next) = (Vec::new(), None::<i64>);
    for (a, _) in all {
        let Some(t) = checked(&p.checks, a) else { continue };
        if l.due(t, now) {
            if seen.insert((*a, t.timestamp())) {
                due.push(*a);
            }
        } else {
            let left = l.max_age - l.reserve - (now - t).num_seconds();
            next = Some(next.map_or(left, |n| n.min(left)));
        }
    }
    (due, next.map(|s| Duration::from_secs(s.max(0) as u64)))
}

/// Для журнала хода: (замеров старше tax.max_age_s, замеров, которым до срока меньше запаса). Ошибок нет.
pub fn tally(checks: &Checks, l: Limits, now: DateTime<Utc>) -> (u64, u64) {
    let (mut gone, mut soon) = (0, 0);
    for t in checks.known_checked_at() {
        let age = (now - t).num_seconds();
        if age > l.max_age {
            gone += 1;
        } else if l.due(t, now) {
            soon += 1;
        }
    }
    (gone, soon)
}
