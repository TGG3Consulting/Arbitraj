//! Файл: core/manual_own/stop_row.rs
//! Что делает: решение 621 — запись «Перевод дольше нормы» экрана «Ручное управление» и Telegram с кнопкой «Прекратить
//! ожидание» (два подтверждения). Текст от времени не зависит: иначе сообщение Telegram правилось бы каждый круг.
//! Кто вызывает: core/manual_feed.rs (records). От чего зависит: stop_wait.rs (WAITS), manual_rows.rs (btn), core/types. Настроек нет.

use crate::core::cash_transfer::row::venue;
use crate::core::engine::lk;
use crate::core::manual_rows::btn;
use crate::core::types::{ManualAction, ManualRecord, RecordKind, SecondAsk};
use crate::notify::human as hu;

use super::stop_wait::{WAITS, Wait};

/// Записи экрана: переводы сделок дольше нормы, старые сверху. Ошибок нет.
pub fn records() -> Vec<ManualRecord> {
    let mut rows: Vec<Wait> = lk(&WAITS).values().filter(|w| w.shown && !w.stop).cloned().collect();
    rows.sort_by_key(|w| w.since);
    rows.iter().map(record).collect()
}

fn record(w: &Wait) -> ManualRecord {
    let (id, to) = (w.late.deal.clone(), hu::venue(&venue(&w.late.to).0));
    let why = format!("{} не зачислены на {to}: в пути с {}, дольше нормы", w.ticker, w.since.format("%d.%m %H:%M UTC"));
    let act = |sure| ManualAction::StopTransferWait { deal_id: id.clone(), sure };
    let ask = format!("Прекратить ожидание {} на {to} по сделке {id}? Сделка остановится, место и монета освободятся. Монеты бот не продаёт и не переводит.", w.ticker);
    let mut b = btn("stop_wait", "Прекратить ожидание", act(false), ask, None, false);
    b.second = Some(SecondAsk {
        action: act(true),
        question: format!("Второе подтверждение: вы проверили {to}, и монеты не зачислены? Придут позже — бот сообщит, продавать будете кнопкой."),
    });
    let text = hu::Msg::new(hu::WARN, RecordKind::TransferWait.title())
        .reason(&why)
        .todo("проверить депозит на площадке; ждать дальше или нажать «Прекратить ожидание»")
        .id(&id)
        .render();
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::TransferWait, &id),
        kind: RecordKind::TransferWait,
        object_id: id.clone(),
        deal_id: id.clone(),
        venue: venue(&w.late.to).0,
        text,
        reason: crate::notify::reason::short(&why),
        reason_full: why,
        buttons: vec![b],
        holders: vec![],
    }
}
