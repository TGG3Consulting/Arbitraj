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
//! Кто вызывает: transfer_chain_hash.rs (record), credit_park.rs (on_tx при set_tx), credit_watch.rs (report).
//! От чего зависит: credit_watch.rs (State), credit_park.rs (ttl), credit_match.rs (fits), deps.rs (журнал, уведомления).
//! Настройки: transfer.credit_amount_tolerance_pct, transfer.max_time_s (получатель и монета); не задана — как до
//! решения 525 (тревога «другой хеш»).

use rust_decimal::Decimal;
use serde_json::json;
use tokio::time::Instant;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::storage::journal::Level;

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

/// Итог для журнала и уведомления.
pub struct Report {
    deal_a: String,
    to: VenueId,
    hash_a: String,
    out: Outcome,
}

enum Outcome {
    /// B закрыта приходом A: (сделка B, приход A, взято, излишек).
    Applied(String, Decimal, Decimal, Decimal),
    /// Приход A вне допуска ожидания B: (сделка B, приход A, ожидание B).
    OutOfTol(String, Decimal, Decimal),
    /// Ждём ожидание или хеш B.
    Waiting,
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
/// хеш засчитанного прихода (B), хеш вывода A. Возвращает: true — сошлось (тревога «другой хеш» и проверка
/// недостачи A не нужны). Ошибок нет: итог — журнал и уведомление.
pub(super) async fn record(
    core: &Core,
    deal_a: &str,
    to: &VenueId,
    coin: &str,
    got: &str,
    tx: &str,
) -> bool {
    let at = At {
        venue: Some(&to.0),
        coin: Some(coin),
    };
    let s = &core.inner.deps.settings;
    let (Ok(tol), Ok(secs)) = (
        s.decimal("transfer.credit_amount_tolerance_pct", at),
        s.integer("transfer.max_time_s", at),
    ) else {
        return false;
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
    let ok = matches!(r.out, Outcome::Applied(_, _, _, x) if x.is_zero());
    report(core.clone(), r).await;
    ok
}

/// Журнал в обе сделки и одно уведомление. Ошибок нет.
pub(super) async fn report(core: Core, r: Report) {
    let deps = &core.inner.deps;
    let (level, code, text, deals) = match &r.out {
        Outcome::Applied(b, got, _, excess) if excess.is_zero() => (
            Level::Info,
            "exec.chain_cross_ok",
            format!(
                "{}: монеты сделки {b} проданы сделкой {}; сделка {b} зачислена приходом вывода {} (хеш {}, {got}) — \
                 перепутаны {}↔{b}, деньги сошлись (решение 525)",
                r.deal_a, r.deal_a, r.deal_a, r.hash_a, r.deal_a
            ),
            json!([r.deal_a, b]),
        ),
        Outcome::Applied(b, got, taken, excess) => (
            Level::Error,
            "exec.chain_hash_mismatch",
            format!(
                "{}: сделка {b} зачислена приходом вывода {} (хеш {}) на {taken} из {got}; излишек {excess} не присвоен \
                 — остаётся на кошельке, проверьте вручную (решение 525)",
                r.deal_a, r.deal_a, r.hash_a
            ),
            json!([r.deal_a, b]),
        ),
        Outcome::OutOfTol(b, got, want) => (
            Level::Error,
            "exec.chain_hash_mismatch",
            format!(
                "{}: приход вывода {} (хеш {}, {got}) не подходит к ожиданию сделки {b} ({want}) в допуске — не \
                 присвоен, проверьте вручную (решение 525)",
                r.deal_a, r.deal_a, r.hash_a
            ),
            json!([r.deal_a, b]),
        ),
        Outcome::Waiting => {
            let text = format!(
                "{}: собственный приход вывода (хеш {}) ждёт сделку, чей приход продан (решение 525)",
                r.deal_a, r.hash_a
            );
            deps.log(
                Level::Info,
                "core.transfer_chain",
                Some(&r.to.0),
                text,
                None,
            )
            .await;
            return;
        }
    };
    deps.log(
        level,
        "core.transfer_chain",
        Some(&r.to.0),
        &text,
        Some(json!({ "deals": deals })),
    )
    .await;
    let tg = crate::notify::human::from_core(code, Some(&r.to.0), &text);
    deps.notify(code, Some(&r.to.0), &tg).await;
}
