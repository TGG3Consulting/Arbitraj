//! Файл: core/fund_book_rows.rs
//! Что делает: решение 577 — записи «Деньги сделки — итог перевода неизвестен» экрана «Ручное управление» (и Telegram
//! тем же зеркалом manual.record, решение 156): каждая запись книги денег сделки в шаге Unknown — шаг (ID операции,
//! время отправки), кнопки «Проверить снова и продолжить» (перевод — история переводов, вывод — точная метка),
//! «Сверено: деньги на счёте вывода», «Сверено: деньги на торговом».
//! Кто вызывает: core/manual_feed.rs (manual_records), fund_book_alert.rs (record_key).
//! От чего зависит: gateway/fund_book.rs, manual_rows.rs (btn), core/types/manual_feed.rs, notify/human.rs.
//! Настройки: нет.

use crate::core::types::{ManualAction as A, ManualRecord, RecordKind};
use crate::gateway::fund_book::{self, Key, Step};
use crate::notify::human::{Msg, STOP};

use super::manual_rows::btn;

/// Ключ записи экрана: «f.<id записи книги>». Ошибок нет.
pub fn record_key(key: &Key) -> String {
    ManualRecord::key_of(RecordKind::FundStep, &key.id())
}

/// Перевода на торговый не было: приход, найденный после перезапуска, на счёте зачисления не виден (fund_book_restart/covers.rs).
pub fn unsent(key: &Key, step: &Step) -> bool {
    key.relay.ends_with(":in") && matches!(step, Step::Unknown { last, .. } if **last == Step::Done)
}

/// Шаг словами — одни для экрана и Telegram. Ошибок нет.
pub fn words(key: &Key, step: &Step) -> String {
    match step {
        Step::Unknown { why, .. } if unsent(key, step) => format!(
            "перевода на торговый не было: {why}. Проверьте счёт зачисления, переведите {} на торговый вручную и нажмите «Сверено: деньги на торговом»",
            key.ticker
        ),
        _ => step.title(),
    }
}

/// Записи экрана по всем ключам книги в шаге Unknown, старые сверху. Ошибок нет: книга недоступна — пусто.
pub fn records() -> Vec<ManualRecord> {
    let mut rows: Vec<(Key, Step)> = fund_book::all()
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, s)| matches!(s.step, Step::Unknown { .. }))
        .map(|(k, s)| (k, s.step))
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.iter().map(|(k, s)| record(k, s)).collect()
}

/// Запись по ключу. Принимает: ключ, шаг. Возвращает: запись с кнопками. Ошибок нет.
fn record(key: &Key, step: &Step) -> ManualRecord {
    let id = key.id();
    let can_check = matches!(step, Step::Unknown { last, .. } if matches!(**last, Step::Moving { .. } | Step::Withdrawing { .. }));
    let text = Msg::new(STOP, RecordKind::FundStep.title())
        .kv("Сделка", key.relay.clone())
        .kv("Биржа", crate::notify::human::venue(&key.venue))
        .kv("Монета", key.ticker.clone())
        .kv("Шаг", words(key, step))
        .render();
    let check = btn(
        "fund_check",
        "Проверить снова и продолжить",
        A::FundCheck { key: id.clone() },
        "Искать перевод (или вывод — по своей метке) в истории биржи с момента отправки до сейчас? POST не повторяется".into(),
        (!can_check).then(|| "искать нечего: шаг без отправленной операции — сверьте вручную".to_string()),
        false,
    );
    let wd = btn(
        "fund_wd",
        "Сверено: деньги на счёте вывода",
        A::FundReconciled { key: id.clone(), withdraw_acc: true },
        "Вы проверили на бирже: деньги сделки лежат на счёте вывода? «Перегнать» сделает только вывод".into(),
        None,
        true,
    );
    let tr = btn(
        "fund_tr",
        "Сверено: деньги на торговом",
        A::FundReconciled { key: id.clone(), withdraw_acc: false },
        "Вы проверили на бирже: деньги на торговом счёте? Запись снимется, дальше — прежним путём".into(),
        None,
        true,
    );
    ManualRecord {
        key: record_key(key),
        kind: RecordKind::FundStep,
        object_id: id,
        deal_id: super::fund_book_core::owner(key.relay.trim_end_matches(":in")).0.to_string(),
        venue: key.venue.clone(),
        text,
        reason: words(key, step),
        reason_full: words(key, step),
        buttons: vec![check, wd, tr],
        holders: Vec::new(),
    }
}
