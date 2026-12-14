//! Файл: core/credit_cross_report.rs
//! Что делает: решение 525 (Б2) — итог перепутанных выводов A↔B (credit_cross.rs): строка журнала core.transfer_chain
//! с id обеих сделок, строка в хронологию сделок A и B (ревью п. 1; видна в интерфейсе — экран сделки), одно
//! уведомление: сошлось — exec.chain_cross_ok; излишек, вне допуска или срок пары вышел (ревью Р2) —
//! exec.chain_hash_mismatch. Пара ждёт хеш B — только журнал (ревью Р1). Здесь же — строка хронологии «ждём хеш
//! отправителя, кандидатов K» (deal_note) для этапа перевода (ревью п. 5).
//! Кто вызывает: credit_cross.rs (record), credit_watch.rs (set_tx → spawn), credit_park_sweep.rs (срок пары, spawn),
//! credit_event.rs (этап «ждём хеш», spawn).
//! От чего зависит: credit_cross.rs (Report, Outcome), ledger.rs (сохранить сделку), deps.rs (журнал, уведомления).
//! Настройки: нет.

use serde_json::json;

use crate::storage::journal::Level;

use super::credit_cross::{Outcome, Report};
use super::engine::{Core, lk};

/// Журнал, хронология обеих сделок и одно уведомление. Ошибок нет.
pub(super) async fn report(core: Core, r: Report) {
    let a = r.deal_a.clone();
    let (level, code, text, b) = match &r.out {
        Outcome::Applied(b, got, _, excess) if excess.is_zero() => (
            Level::Info,
            "exec.chain_cross_ok",
            format!(
                "{a}: монеты сделки {b} проданы сделкой {a}; сделка {b} зачислена приходом вывода {a} (хеш {}, {got}) — \
                 перепутаны {a}↔{b}, деньги сошлись (решение 525)",
                r.hash_a
            ),
            Some(b.clone()),
        ),
        Outcome::Applied(b, got, taken, excess) => (
            Level::Error,
            "exec.chain_hash_mismatch",
            format!(
                "{a}: сделка {b} зачислена приходом вывода {a} (хеш {}) на {taken} из {got}; излишек {excess} не \
                 присвоен — остаётся на кошельке, проверьте вручную (решение 525)",
                r.hash_a
            ),
            Some(b.clone()),
        ),
        Outcome::OutOfTol(b, got, want) => (
            Level::Error,
            "exec.chain_hash_mismatch",
            format!(
                "{a}: приход вывода {a} (хеш {}, {got}) не подходит к ожиданию сделки {b} ({want}) в допуске — не \
                 присвоен, проверьте вручную (решение 525)",
                r.hash_a
            ),
            Some(b.clone()),
        ),
        Outcome::Expired => (
            Level::Error,
            "exec.chain_hash_mismatch",
            format!(
                "{a}: засчитан чужой приход, а сделка, чей это вывод, не получила хеш за transfer.max_time_s; \
                 собственный приход {a} (хеш {}) не присвоен — проверьте вручную (решение 525)",
                r.hash_a
            ),
            None,
        ),
        Outcome::Waiting => {
            let text = format!(
                "{a}: биржа отдала хеш вывода {} — засчитан приход другого вывода; ждём хеш вывода той сделки \
                 (решение 525)",
                r.hash_a
            );
            core.inner
                .deps
                .log(
                    Level::Info,
                    "core.transfer_chain",
                    Some(&r.to.0),
                    &text,
                    None,
                )
                .await;
            deal_note(&core, &a, &text).await;
            return;
        }
    };
    let deps = &core.inner.deps;
    let deals = json!([a, b]);
    deps.log(
        level,
        "core.transfer_chain",
        Some(&r.to.0),
        &text,
        Some(json!({ "deals": deals })),
    )
    .await;
    deal_note(&core, &a, &text).await;
    if let Some(b) = &b {
        deal_note(&core, b, &text).await;
    }
    let tg = crate::notify::human::from_core(code, Some(&r.to.0), &text);
    deps.notify(code, Some(&r.to.0), &tg).await;
}

/// Строка в хронологию сделки (и сохранить) — как transfer_locked.rs note. Сделки нет в учёте — ничего. Ошибок нет.
pub(super) async fn deal_note(core: &Core, deal: &str, text: &str) {
    let d = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return;
        };
        d.note(text.to_string());
        d.clone()
    };
    super::ledger::save(core, &d).await;
}
