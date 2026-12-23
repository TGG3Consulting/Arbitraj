//! Файл: core/manual_own/partial_row.rs
//! Что делает: решение 588 — запись «Частичная покупка — ждёт разбора другой сделки» экрана «Ручное управление» (и Telegram,
//! notify/mirror*.rs): сколько монет, где лежат, вложено, чьего разбора ждём; кнопки «Продать на бирже сейчас» (монеты на DEX —
//! «Продать на DEX сейчас») и «Беру на себя». Текст уведомления deal.partial_waits_review на них указывает.
//! Кто вызывает: manual_feed.rs (Core::manual_records), sale_price.rs (position).
//! От чего зависит: partial_wait.rs (rows), manual_rows.rs (btn), notify/human.rs, deal_card.rs, engine.rs.
//! Настройки: нет.

use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::manual_rows::btn;
use crate::core::types::{ManualAction, ManualRecord, RecordKind};
use crate::notify::human as hu;

/// Записи ждущих частичных сделок, старые сверху. Ошибок нет: сделки нет в учёте этого ядра — без записи.
pub fn records(core: &Core) -> Vec<ManualRecord> {
    let rows = super::partial_wait::rows();
    let mut v: Vec<(Deal, String)> = {
        let deals = lk(&core.inner.deals);
        rows.into_iter().filter_map(|(id, z)| Some((deals.get(&id)?.clone(), z))).collect()
    };
    v.sort_by_key(|(d, _)| d.started_at);
    v.iter().map(|(d, z)| record(d, z)).collect()
}

/// Ждущая сделка для оценки до «Да» (sale_price.rs, sale_preview.rs): считается как остановленная — кнопка её остановит.
/// Принимает: ядро, id сделки. Возвращает: копию или None — ожидания уже нет. Ошибок нет.
pub fn position(core: &Core, id: &str) -> Option<Deal> {
    super::partial_wait::waits(id)?;
    let d = lk(&core.inner.deals).get(id).cloned()?;
    Some(Deal { step: Step::Halted, ..d })
}

/// Запись одной сделки. Принимает: сделку, id сделки, разбора которой ждём. Ошибок нет.
pub fn record(d: &Deal, z: &str) -> ManualRecord {
    let (id, t, v) = (&d.id, &d.direction.asset.ticker, hu::venue(&d.at.0));
    let q = d.qty.normalize();
    let why = format!("ждёт разбора сделки {z}: исход её продажи {t} на {} неизвестен", hu::venue(&d.direction.sell_on.0));
    let place = if hu::is_dex(&d.at.0) { "DEX" } else { "бирже" };
    let text = hu::Msg::new(hu::STOP, RecordKind::PartialWait.title())
        .card(crate::core::deal_card::card(d))
        .kv("Монеты", format!("{} {t} на {v}", hu::qty(d.qty)))
        .kv("Вложено", hu::usd(d.invested))
        .reason(&why)
        .todo(format!("разобрать сделку {z} — эта пойдёт дальше сама; или решить сейчас кнопкой"))
        .id(id);
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::PartialWait, id),
        kind: RecordKind::PartialWait,
        object_id: id.clone(),
        deal_id: id.clone(),
        venue: d.at.0.clone(),
        text: text.render(),
        reason: crate::notify::reason::short(&why),
        reason_full: why,
        holders: Vec::new(),
        buttons: vec![
            btn(
                "part_sell",
                &format!("Продать на {place} сейчас"),
                ManualAction::PartialSell { deal_id: id.clone() },
                format!("Продать {q} {t} на {v} по рынку? Порог убытка не проверяется. Сделка {z} останется неразобранной."),
                None,
                false,
            ),
            btn(
                "part_take",
                "Беру на себя",
                ManualAction::PartialTake { deal_id: id.clone() },
                format!("Забрать {q} {t} на {v} на себя? Бот спишет их из учёта. Сделка {z} останется неразобранной."),
                None,
                true,
            ),
        ],
    }
}
