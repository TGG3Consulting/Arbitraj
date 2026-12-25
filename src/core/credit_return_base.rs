//! Проверка снимка торгового счёта MEXC до обратного перевода монеты сделки.
//! Вызывается transfers::go только на возврате после зачисленного исходного вывода.
//! Решение 524: свой предыдущий вывод (ID withdrawal) в реестре chain_open.rs возврат не ждёт; чужой открытый вывод
//! той же монеты — ждёт до предела, в тексте срыва — чужой вывод и срок его записи.
//! Решение 681: повторный выбор (return_again.rs once) — одно чтение без ожидания; каждая причина — строкой журнала один раз.
//! Интервал venue.status_poll_ms и предел transfer.max_time_s берутся из настроек.
use super::{NEXT, READS, Slot, Snap, read};
use crate::core::credit_snap::snapshot_of;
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
) -> Option<String> {
    if to.0 != "mexc" {
        return None;
    }
    let deals = lk(&core.inner.deals);
    let own = deals.get(deal)?;
    if own.step != crate::core::deal::Step::Transfer
        || own.transit_to.as_ref() != Some(to)
        || &own.at != from
        || own.held_asset() != a
    {
        return None;
    }
    let [.., sent, received] = own.transfers.as_slice() else {
        return None;
    };
    previous_withdrawal(sent, received, from, to, a).then(|| sent.venue_ref.clone())
}

/// Что делает: пара (вывод, зачисление) — собственный предыдущий вывод сделки на `to`. Принимает: вывод, зачисление,
/// площадки, монету. Возвращает: да/нет. Ошибок нет.
pub(in crate::core) fn previous_withdrawal(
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
    // Решение 681: повторный выбор выхода ждать не умеет — одно чтение: чисто или срыв.
    let once = crate::core::return_again::once(deal);
    let interval = crate::core::credit_alert::wait_ms(core, to).filter(|ms| *ms > 0 && !once);
    let owner = || {
        lk(&core.inner.deals)
            .get(deal)
            .map(|d| (d.step, d.updated_at))
    };
    let mark = owner();
    let begin = tokio::time::Instant::now();
    // Решение 681: записанные причины (вид и ID сделок) — каждая строкой журнала один раз за ожидание: у двух сделок одного
    // счёта «занят» и настоящая причина чередуются на каждом чтении.
    let mut reported: Vec<String> = Vec::new();
    loop {
        let observed = Box::pin(read(core, deal, to, a, Some(withdrawal))).await;
        if owner() != mark || mark.is_none() {
            return Err(format!(
                "{deal}: состояние сделки изменилось до отправки возврата"
            ));
        }
        let why = match snapshot_of(observed) {
            Ok(outsiders) => {
                let key = NEXT.fetch_add(1, Ordering::Relaxed);
                READS
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(key, Slot::Done(Ok((outsiders, Utc::now()))));
                return Ok(Snap { key });
            }
            // Решение 524 (В-1): причина словами — у чужого открытого вывода ID, монета, сделка и срок записи.
            Err(w) => w,
        };
        let full = why.full().map(|e| serde_json::json!({ "error": e }));
        let (key, why) = (why.key(), why.text(&a.ticker));
        if !reported.contains(&key) {
            deps.log(
                crate::storage::journal::Level::Info,
                "core.credit_fact",
                Some(&to.0),
                format!("{deal}: проверяем остаток после собственного вывода {withdrawal}: {why}"),
                full,
            )
            .await;
            reported.push(key);
        }
        let Some((ms, remaining)) =
            interval.zip(limit.and_then(|s| Duration::from_secs(s).checked_sub(begin.elapsed())))
        else {
            return Err(format!(
                "{deal}: возврат не отправлен: после вывода {withdrawal} на {} {why}",
                to.0
            ));
        };
        tokio::time::sleep(Duration::from_millis(ms).min(remaining)).await;
    }
}

/// При любом положительном locked по общему балансу принадлежность остатка
/// не установлена, в том числе при первом снимке после перезапуска. Решение 524: в коде — credit_snap::snapshot_of;
/// эта форма — эталон для теста эквивалентности (Т1).
#[cfg(test)]
fn clean_snapshot(snapshot: Option<(Decimal, Decimal)>) -> Option<Decimal> {
    let (outsiders, locked) = snapshot?;
    locked.is_zero().then_some(outsiders)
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
        let held = Decimal::new(2357917, 2); // Значение REST передано владельцем. Само тело REST в архиве отсутствует.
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
        assert_eq!(clean_snapshot(Some((old, held))), None);
        assert_eq!(clean_snapshot(None), None);
        assert_eq!(clean_snapshot(Some((Decimal::ONE, Decimal::ONE))), None);
        // Посторонний остаток после снятия блокировки не передаётся сделке.
        for foreign in [Decimal::ZERO, Decimal::ONE] {
            let pending = credit_split::Pending {
                id: "20261130155314560INX".into(),
                record: credit,
                outsider: clean_snapshot(Some((foreign, Decimal::ZERO))),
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

    /// Решение 524, Т1: snapshot_of ≡ clean_snapshot на числах INX 30.11 (locked = запись 23567.17, свободно 0/1).
    #[test]
    fn t1_snapshot_of_equals_clean_snapshot_on_inx() {
        use crate::core::credit_snap::NoSnap;
        let held = Decimal::new(2357917, 2);
        for x in [
            Some((Decimal::ZERO, held)),
            Some((Decimal::ONE, Decimal::ZERO)),
            Some((Decimal::ZERO, Decimal::ZERO)),
            None,
        ] {
            let r = snapshot_of(x.ok_or(NoSnap::Ambiguous));
            assert_eq!(r.clone().ok(), clean_snapshot(x));
            if let Some((_, l)) = x.filter(|(_, l)| !l.is_zero()) {
                assert_eq!(r, Err(NoSnap::Locked(l)));
            }
        }
    }
}
