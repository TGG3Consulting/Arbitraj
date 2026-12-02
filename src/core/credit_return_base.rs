//! Проверка снимка торгового счёта MEXC до обратного перевода монеты сделки.
//! Вызывается transfers::go только на возврате после зачисленного исходного вывода.
//! Интервал venue.status_poll_ms и предел transfer.max_time_s берутся из настроек.
use super::{NEXT, READS, Slot, Snap, read};
use crate::core::engine::{Core, lk};
use crate::core::types::{Asset, Transfer, TransferStatus, VenueId};
use chrono::Utc;
use rust_decimal::Decimal;
use std::sync::atomic::Ordering;

/// Последняя полностью записанная пара вывода этой сделки и его зачисления.
/// Вариант возврата на MEXC: её счёт может ещё отражать уже ушедшие в сеть
/// монеты в locked. ID вывода и два совпавших хеша связывают ноги сделки.
pub(in crate::core) fn returning(
    core: &Core,
    deal: &str,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
) -> Option<(String, Decimal)> {
    if to.0 != "mexc" {
        return None;
    }
    let deals = lk(&core.inner.deals);
    let own = deals.get(deal)?;
    if &own.at != from || &own.direction.asset != a {
        return None;
    }
    let [.., sent, received] = own.transfers.as_slice() else {
        return None;
    };
    previous_withdrawal(sent, received, from, to, a).then(|| (sent.venue_ref.clone(), sent.amount))
}

fn previous_withdrawal(
    sent: &Transfer,
    received: &Transfer,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
) -> bool {
    sent.venue == *to
        && received.venue == *from
        && sent.status == TransferStatus::Sent
        && received.status == TransferStatus::Credited
        && received.asset == *a
        && !sent.venue_ref.is_empty()
        && sent.amount > Decimal::ZERO
        && received.amount > Decimal::ZERO
        && matches!((&sent.tx_hash, &received.tx_hash), (Some(x), Some(y)) if crate::gateway::tx_hash::same(x,y))
}

/// До первого POST возврата. Если блокировка осталась, её принадлежность пока
/// неизвестна. После разблокировки новый снимок по-прежнему защищает чужие средства.
/// При ручном перехвате, истечении срока или отсутствии факта POST не производится.
pub(in crate::core) async fn before_return(
    core: &Core,
    deal: &str,
    to: &VenueId,
    a: &Asset,
    withdrawal: &str,
    debit: Decimal,
) -> Result<Snap, String> {
    use crate::settings::read::At;
    use std::time::Duration;
    let deps = &core.inner.deps;
    let coin = crate::core::coin_key::scope_id(a);
    let limit = deps
        .settings
        .integer(
            "transfer.max_time_s",
            At {
                venue: Some(&to.0),
                coin: Some(&coin),
            },
        )
        .ok();
    let interval = crate::core::credit_alert::wait_ms(core, to).filter(|ms| *ms > 0);
    let owner = || {
        lk(&core.inner.deals)
            .get(deal)
            .map(|d| (d.step, d.updated_at))
    };
    let mark = owner();
    let begin = tokio::time::Instant::now();
    let mut reported = false;
    let mut lock = ReturnLock {
        debit,
        observed: false,
    };
    loop {
        let observed = Box::pin(read(core, deal, to, a)).await;
        if owner() != mark || mark.is_none() {
            return Err(format!(
                "{deal}: состояние сделки изменилось до отправки возврата"
            ));
        }
        if let Some(outsiders) = lock.snapshot(observed) {
            let key = NEXT.fetch_add(1, Ordering::Relaxed);
            READS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(key, Slot::Done(Some((outsiders, Utc::now()))));
            return Ok(Snap { key });
        }
        let why = match observed {
            Some((_, locked)) => format!("торговый счёт показывает locked {locked} {}", a.ticker),
            None => "нет однозначного снимка торгового счёта".into(),
        };
        let Some((ms, remaining)) =
            interval.zip(limit.and_then(|s| Duration::from_secs(s).checked_sub(begin.elapsed())))
        else {
            return Err(format!(
                "{deal}: возврат не отправлен: после вывода {withdrawal} на {} {why}",
                to.0
            ));
        };
        if !reported {
            deps.log(
                crate::storage::journal::Level::Info,
                "core.credit_fact",
                Some(&to.0),
                format!("{deal}: проверяем остаток после собственного вывода {withdrawal}: {why}"),
                None,
            )
            .await;
            reported = true;
        }
        tokio::time::sleep(Duration::from_millis(ms).min(remaining)).await;
    }
}

/// При первом снимке мелкая чужая блокировка безопасно остаётся в outsider.
/// Как только наблюдалась возможная блокировка исходного дебета, частичное
/// снятие не доказывает, кому принадлежит остаток. Ждём чистого снимка.
struct ReturnLock {
    debit: Decimal,
    observed: bool,
}

impl ReturnLock {
    fn snapshot(&mut self, snapshot: Option<(Decimal, Decimal)>) -> Option<Decimal> {
        let (outsiders, locked) = snapshot?;
        self.observed |= locked >= self.debit;
        (!self.observed || locked.is_zero()).then_some(outsiders)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{credit_base, credit_split, remain_others::Others};
    use serde_json::Value;

    #[test]
    fn inx_old_lock_is_never_foreign_and_unrelated_free_stays_foreign() {
        let journal: Value = serde_json::from_str(include_str!(
            "../../tests/data/return_credit_2026-11-30/inx-journal.json"
        ))
        .unwrap();
        let rows = journal.as_array().unwrap();
        let held = Decimal::new(2357917, 2); // Из строки /api/v3/account в разборе владельца.
        let credit: Decimal = rows.iter().find(|r| r["id"] == 18752483).unwrap()["message"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let old = credit_base::outsider_of(held, &Others::default(), Decimal::ZERO).unwrap();
        assert!((credit - old).max(Decimal::ZERO).is_zero());
        let mut lock = ReturnLock {
            debit: held,
            observed: false,
        };
        assert_eq!(lock.snapshot(Some((old, held))), None);
        assert_eq!(lock.snapshot(None), None);
        assert_eq!(lock.snapshot(Some((Decimal::ONE, Decimal::ONE))), None);
        // Посторонний остаток после снятия блокировки не передаётся сделке.
        for foreign in [Decimal::ZERO, Decimal::ONE] {
            let pending = credit_split::Pending {
                id: "20261130155314560INX".into(),
                record: credit,
                outsider: lock.snapshot(Some((foreign, Decimal::ZERO))),
                seen: None,
            };
            let split = credit_split::split(&credit_split::Input {
                fact: credit + foreign,
                confirmed: Decimal::ZERO,
                pending: vec![pending],
                unclear: false,
                hold_pct: Decimal::ZERO,
                tol_pct: Decimal::ZERO,
            });
            assert_eq!(split.outsider, foreign);
            assert_eq!(split.share_of("20261130155314560INX"), Some(credit));
        }
    }
}
