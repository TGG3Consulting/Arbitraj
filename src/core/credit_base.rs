//! Файл: core/credit_base.rs
//! Что делает: решение 413 (t198, кейс 6) — «посторонние» монеты на счёте биржи-получателя перед зачислением перевода
//! монеты сделки: баланс счёта (торговый + перекладываемые на торговый, free + locked — remain_read.rs fact_at) минус
//! учёт сделок этой монеты на счёте (подтверждённые — их количество; ждущие доли — запись × (1 − ожидаемое удержание));
//! не меньше 0. Это ручные, старые, пыль закрытых сделок — их распределение долей (credit_split.rs) не отдаёт ни одной
//! сделке.
//!
//! Ревью t198 (С1): снимок снимается ОДНОВРЕМЕННО с выводом (вывод его не ждёт). Повторное ревью (С-2): снимок
//! принимается, только если ответ баланса получен ДО того, как отправитель вернул хеш вывода (seal в transfers.rs до
//! ожидания зачисления): депозит возможен только после транзакции в сети, значит в таком снимке монет этого перевода
//! нет. Третье ревью (С-Ж): seal — сразу после ответа на запрос вывода (вывод принят), не после хеша. Не успело,
//! упало, учёт сделок за чтение сдвинулся или замок счёта не взят сразу (credit_lock.rs fact_try) — снимка нет
//! (правило Б3: доля не выше запись × (1 − ожидаемое удержание)).
//! Ревью t198 (Б1): через счёт идёт сделка в пути (шаг «перевод») — её монеты могли уже прийти, а записи депозита ещё
//! нет: такой снимок неоднозначен — не пишется (None), «посторонними» её монеты не становятся никогда.
//! Ревью t198: снимок привязан к переводу — к хешу транзакции вывода (bind при зачислении), а не к сделке и бирже;
//! сорванный перевод снимает свою ячейку (Drop у Snap). Сохранение — в учёте сделки (Deal.credit.outsider, SQLite):
//! перезапуск его не теряет.
//! Кто вызывает: core/transfers.rs (start — перевод монеты сделки на биржу, seal — хеш вывода получен, bind — после
//! зачисления),
//! core/credit_fact.rs (take).
//! От чего зависит: remain_read.rs (fact_at), remain_others.rs (учёт других), credit_lock.rs, deposit_hold.rs,
//! trade_ops.rs, native.rs, gateway/tx_hash.rs, engine.rs.
//! Решение 524: снимок пишется только при locked = 0 торгового счёта и без открытых выводов этой монеты с этой биржи,
//! засчитанных по блокчейну (chain_open.rs через Others.chain_open); причина отказа (credit_snap.rs NoSnap) — в
//! хронологию сделки (credit_fact.rs on_credit) и тревогу по смене состояния (credit_snap.rs edge).
//! Решение 681: возврат другой сделки, который ещё не запросил вывода (return_prep.rs), снимку не мешает (remain_others.rs).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{Asset, VenueId};
use crate::gateway::contract::VenueKind;

use super::credit_snap::{NoSnap, Way, snapshot_of};
use super::engine::{Core, lk};

/// Итог чтения снимка.
#[derive(Debug, Clone, PartialEq)]
enum Slot {
    /// Чтение идёт.
    Reading,
    /// Готово до хеша вывода: посторонние и момент ответа баланса или причина, почему снимка нет (решение 524).
    Done(Result<(Decimal, DateTime<Utc>), NoSnap>),
    /// Отправитель вернул хеш раньше ответа баланса — снимок недействителен (повторное ревью, С-2).
    Late,
}

/// Чтения: номер перевода → итог.
static READS: LazyLock<Mutex<HashMap<u64, Slot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Хеш вывода → (посторонние, момент снимка).
type Bound = HashMap<(String, VenueId, String), Result<(Decimal, DateTime<Utc>), NoSnap>>;

/// Снимки, привязанные к хешу вывода (нижний регистр, без 0x) — до записи зачисления в сделку.
static BOUND: LazyLock<Mutex<Bound>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Номера переводов.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Снимок одного перевода. Сорванный перевод (Snap выброшен без bind) снимает свою ячейку.
pub struct Snap {
    key: u64,
}

impl Drop for Snap {
    fn drop(&mut self) {
        READS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
    }
}

/// Хеш в ключ (как gateway::tx_hash::same: нижний регистр, без 0x, до «:»). Ошибок нет.
fn norm(tx: &str) -> String {
    let t = tx.split(':').next().unwrap_or(tx).to_ascii_lowercase();
    t.trim_start_matches("0x").to_string()
}

/// Что делает: начинает снимок посторонних перед выводом монеты сделки `deal` на биржу `to` (DEX-получатель, нативная
/// монета — нет). Вывод не ждёт (шапка). Принимает: ядро, ID сделки, получателя, монету. Возвращает: снимок перевода
/// (None — не нужен). Ошибок нет.
pub fn start(core: &Core, deal: &str, to: &VenueId, a: &Asset) -> Option<Snap> {
    if super::trade_ops::kind(core, to) != Ok(VenueKind::Cex) || super::native::is_native(core, a) {
        return None;
    }
    let key = NEXT.fetch_add(1, Ordering::Relaxed);
    READS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, Slot::Reading);
    let (c, id, to, a) = (core.clone(), deal.to_string(), to.clone(), a.clone());
    // Решение 502: класс срочности родителя (Trade на пути сделки) — в задачу (task_local не наследуется).
    tokio::spawn(crate::gateway::urgency::inherit(async move {
        // Решение 524: снимок только при locked = 0 (snapshot_of).
        let r = snapshot_of(Box::pin(read(&c, &id, &to, &a, None)).await);
        let v = r.clone().map(|outsiders| (outsiders, Utc::now()));
        {
            let mut m = READS.lock().unwrap_or_else(|p| p.into_inner());
            // Хеш уже вернулся (Late) или перевод сорван (ячейки нет) — ответ не нужен.
            if let Some(slot) = m.get_mut(&key)
                && matches!(slot, Slot::Reading)
            {
                *slot = Slot::Done(v);
            }
        }
        // Решение 524: тревога по смене состояния — после ячейки, путь сделки её не ждёт.
        super::credit_snap::edge(&c, &id, &to, &a, &r).await;
    }));
    Some(Snap { key })
}

/// Что делает: площадка приняла вывод (ответ на запрос вывода, transfers.rs; третье ревью С-Ж) — чтение, не ответившее
/// к этому моменту, недействительно (депозит возможен только после транзакции в сети, а снимок — только без её монет).
/// Принимает: снимок перевода. Ошибок нет.
pub fn seal(snap: Option<&Snap>) {
    let Some(s) = snap else { return };
    let mut m = READS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(slot) = m.get_mut(&s.key)
        && matches!(slot, Slot::Reading)
    {
        *slot = Slot::Late;
    }
}

/// Что делает: зачисление получено — снимок, готовый до хеша (seal), привязывается к хешу вывода; иначе ничего
/// (правило Б3); решение 524: причина отказа тоже привязывается (в хронологию). Принимает: снимок перевода, хеш вывода. Ошибок нет.
pub fn bind(snap: Option<Snap>, deal: &str, to: &VenueId, tx: Option<&str>) {
    let (Some(s), Some(tx)) = (snap, tx) else {
        return;
    };
    let slot = READS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&s.key)
        .cloned();
    let v = match slot {
        Some(Slot::Done(v)) => v,
        Some(Slot::Late) => Err(NoSnap::Late),
        _ => return,
    };
    BOUND
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert((deal.to_owned(), to.clone(), norm(tx)), v);
}

/// Что делает: забирает снимок по хешу вывода (credit_fact::on_credit — сразу после зачисления в той же задаче
/// перевода: bind и take идут подряд, запись без take не остаётся). Принимает: хеш вывода (None — снимка нет).
/// Возвращает: (посторонние, момент снимка), причина отказа (решение 524) или None — снимок не снимался. Ошибок нет.
pub fn take(
    deal: &str,
    to: &VenueId,
    tx: Option<&str>,
) -> Option<Result<(Decimal, DateTime<Utc>), NoSnap>> {
    let tx = tx?;
    BOUND
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&(deal.to_owned(), to.clone(), norm(tx)))
}

/// Что делает: посторонние по учёту других (чистая функция): сделка в пути через счёт — None (ревью Б1); иначе
/// max(0, факт − подтверждённые − ждущие × (1 − ожидаемое удержание)). Принимает: факт, других, ожидаемое удержание %.
/// Возвращает: посторонние или None. Ошибок нет.
pub fn outsider_of(
    fact: Decimal,
    o: &super::remain_others::Others,
    hold_pct: Decimal,
) -> Option<Decimal> {
    // Решение 524: открытые выводы с этого счёта, засчитанные по блокчейну (chain_open.rs), — снимка нет.
    if !o.unclear.is_empty() || !o.leaving.is_empty() || !o.chain_open.is_empty() {
        return None;
    }
    let keep = Decimal::ONE - hold_pct / Decimal::ONE_HUNDRED;
    let pending: Decimal = o.pending.iter().map(|p| p.record * keep).sum();
    Some((fact - o.qty - pending).max(Decimal::ZERO))
}

/// Что делает: чтение снимка: учёт других до и после чтения баланса одинаков — outsider_of, иначе причина.
/// Принимает: ядро, ID сделки, получателя, монету, ID своего вывода (решение 524: возврат его не ждёт; None — нет).
/// Возвращает: (посторонние, locked) или причина отказа (NoSnap). Ошибок нет.
async fn read(
    core: &Core,
    deal: &str,
    to: &VenueId,
    a: &Asset,
    skip: Option<&str>,
) -> Result<(Decimal, Decimal), NoSnap> {
    let own = lk(&core.inner.deals).get(deal).cloned().ok_or(NoSnap::Ambiguous)?;
    // Третье ревью (С-Ж): замок не ждём — занято продажей, снимка нет (баланс не читаем).
    let _g = super::credit_lock::fact_try(to, a).ok_or(NoSnap::Busy)?;
    // Четвёртое ревью (С-7): продажа с неизвестным исходом на счёте — снимок неоднозначен.
    if super::credit_lock::unsure(core, to, a, deal) {
        return Err(NoSnap::SaleUnsure);
    }
    let others = |s: Option<&str>| {
        let mut o = super::remain_others::on_account(core, &own, to);
        o.chain_open.retain(|x| Some(x.venue_ref.as_str()) != s);
        o
    };
    let before = others(skip);
    let (free, locked) = Box::pin(super::remain_read::fact_parts(core, &own, to))
        .await
        .map_err(|(e, g)| NoSnap::Unread(g.map(|x| x.code), e))?;
    let after = others(skip);
    if before.qty != after.qty
        || before.pending != after.pending
        || before.unclear != after.unclear
        || before.leaving != after.leaving
        || before.chain_open != after.chain_open
    {
        return Err(NoSnap::Shifted);
    }
    let outsiders = outsider_of(
        free + locked,
        &after,
        super::deposit_hold::expected_pct(core, to, a),
    );
    match outsiders {
        Some(x) => Ok((x, locked)),
        None if after.unclear.is_empty() && after.leaving.is_empty() => Err(NoSnap::ChainOpen(after.chain_open)),
        None => Err(NoSnap::Way(way(to, after))),
    }
}

/// Решение 681: чьи монеты мешают снимку — по причинам. Признак готовящегося возврата мог сняться после учёта: сделка тогда
/// названа «в пути сюда», чем и стала. Принимает: получателя, учёт других. Ошибок нет.
fn way(to: &VenueId, o: super::remain_others::Others) -> Way {
    let rests: Vec<String> = o.rests.into_iter().map(|r| r.0).collect();
    let coming = o.unclear.into_iter().filter(|id| !rests.contains(id));
    let (prep, here) = coming.partition(|id| super::return_prep::waiting(id, to));
    Way { here, prep, rests, leaving: o.leaving, open: o.chain_open }
}

#[path = "credit_return_base.rs"]
mod return_base;
pub(super) use return_base::{before_return, returning};
#[cfg(test)]
pub(super) use return_base::previous_withdrawal as previous;
