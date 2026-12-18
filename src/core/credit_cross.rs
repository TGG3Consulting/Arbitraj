//! Файл: core/credit_cross.rs
//! Что делает: решение 525 (Б2, решение судьи, Тигран согласен) — перепутанные выводы одной монеты на один кошелёк.
//! Сделка A засчитана по блокчейну (решение 151) приходом с хешем hash_B, а биржа-отправитель отдала хеш вывода A —
//! hash_A (transfer_chain_hash.rs, ветка «другая транзакция»). Тогда приход вывода B продан сделкой A, а собственный
//! приход A (по точному хешу hash_A) лежит в списке ждущих хеш (credit_park.rs). Ожидание сделки B (хеш вывода B =
//! hash_B) закрывается приходом A явным механизмом — Expect.accept_tx = hash_A (credit_watch.rs Expect::ours):
//! - B берёт min(приход A, ожидание B) и только если |приход A − ожидание B| ≤ ожидание B · допуск/100;
//! - излишек сверх ожидания B — «не присвоено» (остаётся на кошельке) + одна тревога exec.chain_hash_mismatch;
//! - отклонение больше допуска — приход A остаётся ждать до срока (потом «внешнее»), тревога exec.chain_hash_mismatch.
//!
//! Сошлось — одна строка журнала в обе сделки и одно сообщение exec.chain_cross_ok, без карантина и кнопок; проверка
//! недостачи сделки A (transfer_chain_fee.rs) не делается — недостачи нет, её монеты продала B.
//! Ожидания B ещё нет или хеш B ещё не известен — пара ждёт (State.crosses, срок transfer.max_time_s) set_tx сделки B.
//! Путь продажи не трогается: всё под замком ожиданий, отчёт — отдельной задачей.
//! Ревью: пара ждёт хеш B — тревоги «другой хеш» нет (Р1); срок пары вышел — тревога (Р2, сторож); строка — в
//! хронологию A и B (credit_cross_report.rs); сошедшиеся сделки не получают ложную тревогу credit_mismatch (settled).
//! Кто вызывает: transfer_chain_hash.rs (record), credit_park.rs (on_tx при set_tx), credit_watch.rs и
//! credit_park_sweep.rs (отчёт), credit_mismatch.rs (settled).
//! От чего зависит: credit_watch.rs (State), credit_park.rs (ttl), credit_match.rs (fits), deps.rs (журнал, уведомления).
//! Настройки: transfer.credit_amount_tolerance_pct, transfer.max_time_s (получатель и монета); не задана — как до
//! решения 525 (тревога «другой хеш»).

use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::core::types::VenueId;
use crate::settings::read::At;

use super::credit_watch::{State, lock, norm};
use super::engine::Core;

/// Пара перепутанных выводов, ждущая ожидание B.
pub(super) struct Cross {
    /// Хеш прихода, проданного сделкой A (это вывод B).
    hash_b: String,
    /// Хеш вывода A от отправителя.
    hash_a: String,
    tol: Decimal,
    deal_a: String,
    to: VenueId,
    pub(super) until: Instant,
}

/// Итог для журнала, хронологии и уведомления (credit_cross_report.rs).
pub struct Report {
    pub(super) deal_a: String,
    pub(super) to: VenueId,
    pub(super) hash_a: String,
    pub(super) out: Outcome,
}

/// Что сказать вызывающему (сверка хеша A, transfer_chain_hash.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Сошлось: тревоги «другой хеш» и проверки недостачи A нет.
    Settled,
    /// Пара ждёт хеш B (ревью Р1): тревоги и проверки недостачи A сейчас нет; итог — при set_tx B или тревога по сроку.
    Waiting,
    /// Не сошлось: тревога уже отправлена здесь; проверка недостачи A — как раньше.
    Alarm,
}

pub(super) enum Outcome {
    /// B закрыта приходом A: (сделка B, приход A, взято, излишек).
    Applied(String, Decimal, Decimal, Decimal),
    /// Приход A вне допуска ожидания B: (сделка B, приход A, ожидание B).
    OutOfTol(String, Decimal, Decimal),
    /// Ждём ожидание или хеш B.
    Waiting,
    /// Ревью Р2: срок пары вышел, а хеш B так и не пришёл.
    Expired,
}

impl Cross {
    /// Ревью Р2: просроченная пара — итог «срок вышел» для тревоги (сторож, credit_park_sweep.rs). Ошибок нет.
    pub(super) fn expired(self) -> Report {
        Report {
            deal_a: self.deal_a,
            to: self.to,
            hash_a: self.hash_a,
            out: Outcome::Expired,
        }
    }
}

/// Сделки сошедшихся пар (A и B) со сроком: у них не шлётся ложная тревога сверки статуса депозита
/// (credit_mismatch.rs, ревью п. 2). Ошибок нет.
pub fn settled(core: &Core, deal: &str) -> bool {
    lock(core).settled.iter().any(|(d, _)| d == deal)
}

/// Пробует закрыть ожидание B приходом A. None — B или приход A ещё не найдены. Ошибок нет.
fn apply(st: &mut State, c: &Cross) -> Option<Outcome> {
    let id = st
        .list
        .iter()
        .find(|(_, e)| e.tx.as_deref() == Some(c.hash_b.as_str()) && e.to == c.to)
        .map(|(id, _)| *id)?;
    let e = st.list.get(&id)?;
    let pos = st.parked.iter().position(|p| {
        p.b.tx_hash.as_deref().map(norm).as_deref() == Some(c.hash_a.as_str())
            && p.b.venue == e.to
            && e.same_wallet(&p.b)
    })?;
    let got = st.parked[pos].b.delta;
    let (deal_b, want) = (e.deal.clone(), e.amount);
    if !super::credit_match::fits(want, got, c.tol) {
        return Some(Outcome::OutOfTol(deal_b, got, want));
    }
    let p = st.parked.remove(pos);
    let taken = got.min(want);
    let mut b = p.b.clone();
    b.delta = taken;
    st.recent.push((p.b, p.until));
    let e = st.list.get_mut(&id)?;
    e.accept_tx = Some(c.hash_a.clone());
    e.hits.push((b, p.close));
    e.wake.notify_one();
    if taken == got {
        st.settled.push((deal_b.clone(), p.until));
        st.settled.push((c.deal_a.clone(), p.until));
    }
    Some(Outcome::Applied(deal_b, got, taken, got - taken))
}

/// set_tx ожидания `id`: ждущая пара с этим хешем B — пробует закрыть. Возвращает: итог или None. Ошибок нет.
pub(super) fn on_tx(st: &mut State, id: u64) -> Option<Report> {
    let tx = st.list.get(&id)?.tx.clone()?;
    let i = st.crosses.iter().position(|c| c.hash_b == tx)?;
    let c = st.crosses.remove(i);
    let out = match apply(st, &c) {
        Some(o) => o,
        None => {
            st.crosses.push(c);
            return None;
        }
    };
    Some(Report {
        deal_a: c.deal_a,
        to: c.to,
        hash_a: c.hash_a,
        out,
    })
}

/// Ветка «другая транзакция» сверки хеша сделки A. Принимает: ядро, сделку A, получателя, область монеты настроек,
/// хеш засчитанного прихода (B), хеш вывода A. Возвращает: Verdict; None — допуск или срок не заданы (как до
/// решения 525). Ошибок нет: итог — журнал, хронология и уведомление.
pub async fn record(
    core: &Core,
    deal_a: &str,
    to: &VenueId,
    coin: &str,
    got: &str,
    tx: &str,
) -> Option<Verdict> {
    let at = At {
        venue: Some(&to.0),
        coin: Some(coin),
    };
    let s = &core.inner.deps.settings;
    let (Ok(tol), Ok(secs)) = (
        s.decimal("transfer.credit_amount_tolerance_pct", at),
        s.integer("transfer.max_time_s", at),
    ) else {
        return None;
    };
    let c = Cross {
        hash_b: norm(got),
        hash_a: norm(tx),
        tol,
        deal_a: deal_a.to_string(),
        to: to.clone(),
        until: Instant::now() + std::time::Duration::from_secs(secs),
    };
    let r = {
        let mut st = lock(core);
        let out = apply(&mut st, &c).unwrap_or(Outcome::Waiting);
        let r = Report {
            deal_a: c.deal_a.clone(),
            to: c.to.clone(),
            hash_a: c.hash_a.clone(),
            out,
        };
        if matches!(r.out, Outcome::Waiting) {
            st.crosses.push(c);
        }
        r
    };
    super::credit_park::kick(core);
    let v = match &r.out {
        Outcome::Applied(_, _, _, x) if x.is_zero() => Verdict::Settled,
        Outcome::Waiting => Verdict::Waiting,
        _ => Verdict::Alarm,
    };
    super::credit_cross_report::report(core.clone(), r).await;
    Some(v)
}
