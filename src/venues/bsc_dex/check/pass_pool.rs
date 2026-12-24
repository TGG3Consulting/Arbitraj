//! Файл: venues/bsc_dex/check/pass_pool.rs
//! Что делает: решения 401, 566, 617 — проба ОДНОГО пула менеджера через исполнители всех кошельков (вынесено из
//! check/pass_cycle.rs — правило длины файла) и запись факта exec/executor/pool_pass.rs:
//! - пул с нативной currency0 (решение 617) — при dex.v4_native_exec = да и только исполнителем v7, тем же порядком;
//! - пул с крючком (нативный и ERC-20 одинаково): факт привязан к отпечатку кода крючка (check/hook_code.rs), снятому ДО
//!   пробы, и живёт два настоящих цикла проб, не меньше 2 × hooks.recheck_interval_s (check/pass_clock.rs). Отпечатка ещё
//!   нет — читается здесь же; не прочитан или срок не задан — «не проверено», проба не идёт. Что проба ловит: доля крючка после обмена — выход считается по приходу (возврат execute
//!   против квотера, не по событию Swap); цена по вызывающему — зовёт тот же исполнитель, что и сделка; продать нельзя —
//!   пул открывают только обе стороны (check/pass_judge.rs).
//!
//! Итог сменил допуск нативного пула — граф CEX ↔ DEX пересобирается (pools/v4_native_stamp.rs moved): без Universal Router
//! пул в граф пускает только исполнитель.
//! Кто вызывает: check/pass_cycle.rs.
//! От чего зависит: check/{pass_probe, pass_judge, pass_flash, pass_clock, hook_code, taxes_util}.rs, exec/executor/{live_proof,
//! pool_gate_native, pool_pass}.rs, pools/{exec_kind, listen, registry, v4_native, v4_native_stamp}.rs.
//! Настройки: hooks.recheck_interval_s (вся система); через pass_probe — см. его шапку.

use std::time::{Duration, Instant};

use alloy_primitives::Address;
use chrono::Utc;

use crate::settings::read::At;
use crate::storage::journal::Level;

use super::super::exec::executor::code::Version;
use super::super::exec::executor::pool_gate_native::{accepted, probe_form};
use super::super::exec::executor::pool_pass::{self, Bound, Fact, Kind, State};
use super::super::exec::executor::live_proof;
use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::pools::v4_native::is_native;
use super::super::pools::{exec_kind, v4_native_stamp};
use super::pass_clock::Clock;
use super::pass_flash::Pair;
use super::pass_judge::Outcome;
use super::taxes_util::Sources;
use super::{hook_code, pass_probe};

/// Проба пула через исполнители всех кошельков с v3. Принимает: состояние пулов, источники встречного токена прохода,
/// пул, только ли неустоявшиеся итоги (нет итога, «не проверено», срок или код крючка вышли, метка отката). Ошибок нет.
pub async fn run(p: &Pools, sources: &Sources, e: &Entry, unsettled: bool, pairs: &[Pair]) {
    let Some((k, hooks)) = probe_form(&p.ctx, e).filter(|(k, _)| k.singleton()) else {
        return;
    };
    let (venue, hooked, native) = (p.ctx.place.id, !hooks.is_zero(), is_native(e));
    let r = &e.pool.reference;
    // Решение 566: пары «исполнитель — владелец» — и исполнитель заёмщика FlashCycle (check/pass_flash.rs).
    for (w, ctx, x, ver, owner) in pairs {
        let (x, ver, owner) = (*x, ver.unwrap_or(Version::V3), *owner);
        // Решение 584: нативную currency0 знает только модуль v7.
        if native && ver != Version::V7 {
            continue;
        }
        // Решение 441 (ревью, п. 1): запись сверяется с кодом версии исполнителя этого кошелька.
        // Решение 461: и записью сети площадки (dex.evm_chain_id).
        let by_record = accepted(e, ver, live_proof::chain_of(&p.ctx), k, hooks);
        let prev = pool_pass::get(venue, x, r);
        let open = || pool_pass::kind_for(venue, x, r, hooked) == Some(Kind::Passed);
        let was_open = open();
        let (deal, settled) = match prev.as_ref().map(|f| &f.state) {
            Some(State::Rejected { deal, .. }) => (*deal, !*deal),
            Some(State::Passed) => (false, was_open),
            _ => (false, false),
        };
        if (by_record && !deal) || (unsettled && settled) {
            continue;
        }
        if !exec_kind::via_executor(ctx, e.family) {
            continue;
        }
        let (state, block, hook) = match bound(p, hooks).await {
            Err(why) => (State::Unchecked(why), None, None),
            Ok(hook) => match pass_probe::run(p, ctx, sources, e, (x, k, hooks), owner).await {
                Ok((o, block)) => (state_of(o), block, hook),
                // Сбой узла, настройки, ключа — прежний факт остаётся (в том числе метка отката сделки) до своего срока.
                Err(_) if prev.is_some() => continue,
                Err(err) => (State::Unchecked(err.message), None, None),
            },
        };
        let fact = Fact { state, at: Utc::now(), block, hook };
        let news = pool_pass::put(venue, x, r, fact.clone());
        if native && open() != was_open {
            v4_native_stamp::moved();
        }
        if !news {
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

/// Часы проб этих Pools: рынок или вселенная площадки. Ошибок нет.
pub fn clock(p: &Pools) -> Clock {
    Clock { venue: p.ctx.place.id, universe: p.only.is_some() }
}

/// Привязка факта пула с крючком — до пробы. Возвращает: None — пул без крючка. Ошибки (текст): отпечаток не прочитан, срок
/// не задан.
async fn bound(p: &Pools, hooks: Address) -> Result<Option<Bound>, String> {
    if hooks.is_zero() {
        return Ok(None);
    }
    let every = p.ctx.settings.integer("hooks.recheck_interval_s", At::default()).map_err(|e| e.message)?;
    clock(p).every(Duration::from_secs(every));
    let venue = p.ctx.place.id;
    // Фоновая сверка (hook_watch.rs) до крючка ещё не дошла — читается здесь, проба её не ждёт.
    if hook_code::get(venue, hooks).is_none() {
        for i in hook_code::read(&p.ctx, &[hooks], "latest").await.map_err(|e| e.message)? {
            hook_code::note(venue, i);
        }
    }
    let seen = hook_code::get(venue, hooks).filter(|s| !s.stale).ok_or("код крючка обновлён, новый ещё не прочитан")?;
    Ok(Some(Bound { clock: clock(p), ident: seen.ident, at: Instant::now() }))
}

/// Итог пробы → факт. Ошибок нет.
fn state_of(o: Outcome) -> State {
    match o {
        Outcome::Passed => State::Passed,
        Outcome::Rejected(why) => State::Rejected { why, deal: false },
        Outcome::Unchecked(why) => State::Unchecked(why),
    }
}
