//! Файл: venues/bsc_dex/check/tax_age_due.rs
//! Что делает: решение 583 (часть B2; требование судьи 19.12 по живому факту 8792 15:23, вариант критика реализации Б2):
//! перепроверка налогов по ВОЗРАСТУ замера. Первый проход после перезапуска 12:16 кончился в 14:38:44 (544 монеты,
//! ≈ 15,7 с на монету) — монеты, измеренные в его начале, стали старше tax.max_age_s (7200 с) раньше, чем до них дошла
//! перепроверка: все кандидаты CEX ↔ DEX отказаны ядром (core/tax_age.rs). Теперь:
//!
//! - порядок прохода внутри яруса — самый старый checked_at первым (нет замера — первее всех; check/probe_order.rs);
//! - ЗАПАС = измеренное ботом время полного прохода × k: среднее время пробы монеты (счётчики C, check/tax_progress.rs, с
//!   учётом параллельности H) × число монет × check.recheck_reserve_k. Монета, которой до tax.max_age_s осталось меньше
//!   запаса, — «на сроке»: следующий полный проход до неё не успеет. Она — ярус 0; уже пройденная в этом проходе — снова,
//!   не больше одного раза за проход (проход конечен); между проходами — «Перепроверить» сразу и сон до ближайшей (step);
//! - монеты без замера не ниже повторов (check/probe_order.rs): цель — ни одна монета не остаётся без замера.
//!
//! Не задана check.recheck_reserve_k или tax.max_age_s, или проб ещё не было — «на сроке» нет (только порядок по возрасту).
//! Пороги tax.* и путь сделки не меняются.
//! Кто вызывает: check/probe_order.rs (Order), check/tax_cycle_steps.rs (step), check/tax_progress.rs (tally).
//! От чего зависит: check/state.rs (checked_at монеты), check/tax_progress.rs (avg_ms), settings.
//! Настройки: tax.max_age_s (вся система), check.recheck_reserve_k [площадка DEX].

use std::collections::HashSet;
use std::time::Duration;

use alloy_primitives::Address;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::core::types::CheckState;
use crate::settings::read::At;

use super::super::ctx::Ctx;
use super::super::pools::listen::Pools;
use super::state::Checks;

/// Имя настройки множителя запаса.
pub const NAME: &str = "check.recheck_reserve_k";

/// Срок замера и запас, секунды.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_age: i64,
    pub reserve: i64,
}

impl Limits {
    /// «На сроке» ли замер `at` в момент `now` (до срока меньше запаса). Ошибок нет.
    pub fn due(&self, at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        (now - at).num_seconds() >= self.max_age - self.reserve
    }
}

/// Срок и запас для прохода из `coins` монет: запас = среднее время пробы монеты × coins × k. Не задана настройка или проб
/// не было — None. Принимает: окружение, итоги проверок, число монет. Ошибок нет.
pub fn limits(ctx: &Ctx, checks: &Checks, coins: usize) -> Option<Limits> {
    let max_age = ctx.settings.integer("tax.max_age_s", At::default()).ok()? as i64;
    let k: Decimal = ctx.dec(NAME).ok()?;
    let avg = checks.progress().avg_ms()?;
    let reserve = (Decimal::from(avg) * Decimal::from(coins as u64) * k / Decimal::from(1000)).ceil().to_i64()?;
    Some(Limits { max_age, reserve })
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

/// Шаг цикла налогов между проходами: монеты списка «на сроке» (один раз на свой checked_at, `seen`) и сколько спать до
/// ближайшей. Принимает: окружение, монеты, память. Ошибок нет: «на сроке» нет — пусто.
pub fn step(p: &Pools, all: &[(Address, String)], seen: &mut HashSet<(Address, i64)>) -> (Vec<Address>, Option<Duration>) {
    step_at(p, all, seen, Utc::now())
}

/// То же на момент `now` (проход во времени — tests/lowload_583_age.rs). Ошибок нет.
pub fn step_at(
    p: &Pools,
    all: &[(Address, String)],
    seen: &mut HashSet<(Address, i64)>,
    now: DateTime<Utc>,
) -> (Vec<Address>, Option<Duration>) {
    let Some(l) = limits(&p.ctx, &p.checks, all.len()) else { return (Vec::new(), None) };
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

/// Для журнала хода: (замеров старше tax.max_age_s, замеров «на сроке»). Ошибок нет.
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
