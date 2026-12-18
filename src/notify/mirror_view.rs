//! Файл: notify/mirror_view.rs
//! Что делает: текст и inline-кнопки записей «Ручного управления» для Telegram (решение 156) — из тех же записей,
//! что рисует экран (core/types/manual_feed.rs): те же кнопки и надписи; недоступная на экране кнопка в Telegram
//! не показывается, её причина — в тексте; кнопка с вводом суммы — та же, ввод через ответ на сообщение (ForceReply).
//! Плюс сообщение-напоминание пачкой: одно сообщение со списком записей и кнопками каждой (лимиты Telegram).
//! Решение 176: в чате «Неудачные» показываются и недоступные кнопки (причина — по нажатию), в «Общем» — как раньше.
//! Решение 408: у записи «своих монет не видно» — ещё «Открыть сделку <ID>» сделок-держателей (ManualRecord.holders).
//! Кто вызывает: notify/mirror.rs, notify/menu.rs (экран «Ручное управление» меню).
//! От чего зависит: core/types/manual_feed.rs, notify/callback.rs (encode, предел callback_data 64 байта),
//! notify/alert_card.rs (карточка сделки, решение 527), notify/tg_text.rs (предел длины пачки).
//! Настройки: нет.
//!
//! callback_data кнопки записи — «<код кнопки>:<ключ записи>», например «sell_now:a.<id алерта>».
//! InlineKeyboardMarkup: https://core.telegram.org/bots/api#inlinekeyboardmarkup

use serde_json::{Value, json};

use crate::core::types::ManualRecord;

use super::callback;

/// Кнопки записи, которые можно показать, и строки «недоступно: причина» для текста.
/// Принимает: запись, приставку надписи (номер записи в напоминании, «» — без номера).
/// Возвращает: (кнопки JSON, строки причин). Кнопка, чей callback_data не влез в предел, — в причинах.
pub fn buttons(r: &ManualRecord, prefix: &str) -> (Vec<Value>, Vec<String>) {
    buttons_for(r, prefix, false)
}

/// Как buttons; all = true (чат «Неудачные», решение 176: «кнопки всегда есть, пока запись не закрыта») — недоступная
/// кнопка тоже показывается, её причина — в тексте и ответом на нажатие (press_record.rs). Ошибок нет.
pub fn buttons_for(r: &ManualRecord, prefix: &str, all: bool) -> (Vec<Value>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    for b in &r.buttons {
        if let Some(why) = &b.disabled {
            notes.push(format!("«{}» недоступна: {why}", b.title));
            if !all {
                continue;
            }
        }
        match callback::encode(&b.code, &r.key) {
            Ok(data) => {
                out.push(json!({ "text": format!("{prefix}{}", b.title), "callback_data": data }))
            }
            Err(e) => notes.push(format!("«{}» — только в интерфейсе: {e}", b.title)),
        }
        if b.input.is_some() {
            notes.push(format!(
                "«{}»: бот спросит сумму — ответьте на его сообщение числом",
                b.title
            ));
        }
    }
    if super::price_query::eligible(r) {
        out.push(super::price_query::button(&r.key, prefix));
    }
    // Решение 408: «Своих монет не видно» — «Открыть сделку <ID>» для сделок-держателей (notify/press_event.rs od).
    let acts: Vec<_> = r
        .holders
        .iter()
        .map(|id| super::acts::e::open_deal(id.as_str()))
        .collect();
    let (kb, more) = super::acts::keyboard(&acts);
    notes.extend(more);
    for row in kb
        .and_then(|k| k["inline_keyboard"].as_array().cloned())
        .unwrap_or_default()
    {
        for mut b in row.as_array().cloned().unwrap_or_default() {
            if let Some(t) = b["text"].as_str().map(|t| format!("{prefix}{t}")) {
                b["text"] = Value::String(t);
            }
            out.push(b);
        }
    }
    (out, notes)
}

/// Сообщение одной записи: заголовок вида, поля записи, причины недоступности; кнопки — по одной в ряду
/// (длинные надписи не обрезаются).
/// Принимает: запись. Возвращает: (текст, клавиатура или None — показать нечего).
pub fn record_message(r: &ManualRecord) -> (String, Option<Value>) {
    record_message_for(r, false)
}

/// Как record_message; all — показывать и недоступные кнопки (чат «Неудачные», решение 176). Ошибок нет.
pub fn record_message_for(r: &ManualRecord, all: bool) -> (String, Option<Value>) {
    let (btns, notes) = buttons_for(r, "", all);
    // Решение 164: текст записи уже со своим заголовком и значком (core/manual_rows.rs, manual_feed.rs).
    let mut text = if super::human::has_head(&r.text) {
        r.text.clone()
    } else {
        format!("Ручное управление: {}\n{}", r.kind.title(), r.text)
    };
    if !notes.is_empty() {
        text.push_str(&format!("\n\n{}", notes.join("\n")));
    }
    let rows: Vec<Value> = btns.into_iter().map(|b| json!([b])).collect();
    let kb = (!rows.is_empty()).then(|| json!({ "inline_keyboard": rows }));
    (text, kb)
}

/// Напоминание пачкой: список записей (номер, вид, поля) и по ряду кнопок на запись с номером в надписи
/// («1 · Продать сейчас»); одна запись — без номеров. Принимает: записи, заголовок.
/// Возвращает: (текст, клавиатура или None).
pub fn batch_message(recs: &[&ManualRecord], header: &str) -> (String, Option<Value>) {
    batch_message_for(recs, header, false)
}

/// Как batch_message; all — показывать и недоступные кнопки (чат «Неудачные», решение 176). Ошибок нет.
pub fn batch_message_for(
    recs: &[&ManualRecord],
    header: &str,
    all: bool,
) -> (String, Option<Value>) {
    // Ревью 527: с карточкой у каждой записи (3 строки) пачка длиннее; fit_text режет хвост — у дальних записей
    // пропали бы «Сделка: <id>» и поля, а кнопки остались бы. Не влезает с карточками — пачка без них (как до 527).
    let full = batch_text(recs, header, all, true);
    if super::tg_text::fits(&full.0) {
        return full;
    }
    batch_text(recs, header, all, false)
}

/// Сборка пачки; card — с карточкой сделки у каждой записи. Принимает: записи, заголовок, all, card. Ошибок нет.
fn batch_text(
    recs: &[&ManualRecord],
    header: &str,
    all: bool,
    card: bool,
) -> (String, Option<Value>) {
    let many = recs.len() > 1;
    let mut text = header.to_string();
    let mut rows = Vec::new();
    for (i, r) in recs.iter().enumerate() {
        let n = i + 1;
        let prefix = if many {
            format!("{n} · ")
        } else {
            String::new()
        };
        let (btns, notes) = buttons_for(r, &prefix, all);
        let num = if many {
            format!("{n}. ")
        } else {
            String::new()
        };
        // Решение 164: у записи свой заголовок — вид записи не повторяем.
        // Решение 527: карточка сделки у каждой записи пачки (telegram() дополняет только первую «Сделка:»).
        let body = if card {
            super::alert_card::with_card(&r.text)
        } else {
            r.text.clone()
        };
        if super::human::has_head(&r.text) {
            text.push_str(&format!("\n\n{num}{body}"));
        } else {
            text.push_str(&format!("\n\n{num}{}\n{body}", r.kind.title()));
        }
        if !notes.is_empty() {
            text.push_str(&format!("\n{}", notes.join("\n")));
        }
        if !btns.is_empty() {
            rows.push(json!(btns));
        }
    }
    let kb = (!rows.is_empty()).then(|| json!({ "inline_keyboard": rows }));
    (text, kb)
}

/// Заголовок напоминания. Принимает: сколько записей ждут действия.
pub fn reminder_header(n: usize) -> String {
    format!("⚠️ Напоминание: ждут вашего решения — {n} (экран «Ручное управление»)")
}

/// Текст сообщения записи после того, как она ушла с экрана. Принимает: прежний текст, итог (None — неизвестен).
pub fn closed_text(old: &str, outcome: Option<&str>) -> String {
    match outcome {
        Some(o) => format!("{old}\n\nВыполнено: {o}"),
        None => format!("{old}\n\nГотово: запись ушла с экрана «Ручное управление»."),
    }
}
