//! Файл: core/cash_transfer/row.rs
//! Что делает: решение 611 — запись «Перевод USDT — исход неизвестен» экрана «Ручное управление» и Telegram с кнопкой
//! «Проверено, снять»: сумма, откуда, куда, причина. Сами записи ведёт record.rs.
//! Кто вызывает: core/manual_feed.rs (records), record.rs (message, venue).
//! От чего зависит: record.rs, manual_rows.rs (btn), notify/human.rs, core/types.
//! Настройки: нет.

use crate::core::engine::{Core, lk};
use crate::core::manual_rows::btn;
use crate::core::types::{ManualAction, ManualRecord, RecordKind, VenueId};
use crate::notify::human as hu;

use super::record::Open;

/// Площадка конца «dex/кошелёк».
pub(in crate::core) fn venue(end: &str) -> VenueId {
    VenueId(end.split('/').next().unwrap_or(end).to_string())
}

/// Конец словами: «BingX», «DEX (w2)».
fn name(end: &str) -> String {
    let v = hu::venue(&venue(end).0);
    end.split_once('/').map_or(v.clone(), |(_, w)| format!("{v} ({w})"))
}

/// Что делать: по следу (clue.rs) зачисление ищет и бот.
fn todo(x: &Open) -> &'static str {
    if x.clue.known() {
        "бот сам ищет зачисление и снимет запись; не нашёл — проверить обе площадки и нажать «Проверено, снять»: до этого сам бот этому получателю USDT не переводит"
    } else {
        "проверить обе площадки и нажать «Проверено, снять»: до этого сам бот этому получателю USDT не переводит"
    }
}

/// Текст записи: экран, Telegram и извещение после перезапуска.
pub(super) fn message(x: &Open) -> hu::Msg {
    hu::Msg::new(hu::STOP, RecordKind::UsdtMove.title())
        .kv("Сумма", hu::amount(x.amount, &x.unit))
        .kv("Откуда", name(&x.from))
        .kv("Куда", name(&x.to))
        .reason(x.check.as_deref().unwrap_or_default())
        .todo(todo(x))
        .id(&x.id)
}

/// Записи экрана «Ручное управление», старые сверху. Ошибок нет.
pub fn records(core: &Core) -> Vec<ManualRecord> {
    let mut rows: Vec<Open> = lk(&core.inner.usdt_moves.open).values().filter(|x| x.check.is_some()).cloned().collect();
    rows.sort_by_key(|x| x.at);
    rows.iter().map(record).collect()
}

fn record(x: &Open) -> ManualRecord {
    let why = x.check.clone().unwrap_or_default();
    let ask = format!(
        "Вы проверили {} и {}: перевод {} дошёл или не уходил? Запись снимется, и бот снова сможет переводить этому получателю.",
        name(&x.from),
        name(&x.to),
        hu::amount(x.amount, &x.unit)
    );
    let act = ManualAction::UsdtMoveChecked { id: x.id.clone() };
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::UsdtMove, &x.id),
        kind: RecordKind::UsdtMove,
        object_id: x.id.clone(),
        deal_id: x.id.clone(),
        venue: venue(&x.from).0,
        text: message(x).render(),
        reason: crate::notify::reason::short(&why),
        reason_full: why,
        buttons: vec![btn("usdt_checked", "Проверено, снять", act, ask, None, false)],
        holders: vec![],
    }
}
