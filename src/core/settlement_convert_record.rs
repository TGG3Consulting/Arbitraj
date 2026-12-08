//! Файл: core/settlement_convert_record.rs.
//! Что делает: запись экрана «Ручное управление» (и та же запись в Telegram — решение 156) для конверсии USDC → USDT
//! денежного круга, не прошедшей по нашей цене (решение владельца 30.11.2026, T-SETTLE-IOC; settlement_convert_miss.rs):
//! - сделка круга (остановлена) — запись вида «остановленная сделка», ключ — id сделки (record);
//! - возврат выручки путём круга (часть возврата «не вернулись», решение владельца 30.11.2026) — запись вида «выручка не
//!   вернулась», ключ — ключ части (usdt_return_parts::key; part).
//!
//! Три кнопки: «Сконвертировано вручную» (ввод суммы USDT), «Оставить как USDC», «Конвертировать по рынку». Кнопок
//! продажи монеты, «Перегнать» и «Перегнано вручную» у такой записи нет — ждут решения деньги (USDC на бирже); без
//! «Продать и перегнать» нет и «Запроса цены» (notify/price_query.rs eligible).
//! Кто вызывает: core/manual_feed.rs (halted_record), core/manual_usdt.rs (usdt_records).
//! От чего зависит: settlement_convert_miss.rs (Miss), manual_rows.rs (btn), deal_card.rs, notify/human.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{ManualAction as A, ManualButton, ManualRecord, RecordKind};
use crate::notify::human::{Msg, STOP, usd};

use super::deal::Deal;
use super::manual_rows::btn;
use super::settlement_convert_miss::Miss;

/// Что делает: запись остановленной сделки круга «конверсия не прошла». Принимает: сделку, её отметку, причину (последняя
/// запись хронологии). Возвращает: запись с тремя кнопками. Ошибок нет.
pub fn record(d: &Deal, miss: &Miss, full: String) -> ManualRecord {
    let what = format!("сделку {}", d.id);
    build(
        d,
        miss,
        full,
        (RecordKind::Halted, &d.id, &what),
        d.proceeds,
    )
}

/// Что делает: запись части возврата выручки, чья конверсия не прошла. Принимает: сделку, ключ части, отметку,
/// причину, сколько USDT этой части уже получено конверсией. Возвращает: запись с тремя кнопками. Ошибок нет.
pub fn part(d: &Deal, key: &str, miss: &Miss, full: String, got: Decimal) -> ManualRecord {
    let what = format!("возврат выручки сделки {}", d.id);
    build(d, miss, full, (RecordKind::UsdtReturn, key, &what), got)
}

/// Общая сборка записи. (вид, ключ объекта — он же deal_id команд, что закрывается — для вопросов).
fn build(
    d: &Deal,
    miss: &Miss,
    full: String,
    (kind, object, what): (RecordKind, &str, &str),
    got: Decimal,
) -> ManualRecord {
    let (cex, s, q) = (&miss.venue, &miss.symbol, &miss.quote);
    let usdc = miss.usdc.normalize();
    let held_label = if miss.why.contains(super::settlement_cash::FREE_MISS) {
        "Зачислено по депозиту"
    } else {
        "Остаток на бирже"
    };
    let mut text = Msg::new(
        STOP,
        format!("Конверсия {s} → {q} не прошла — ждёт решения"),
    )
    .card(super::deal_card::card(d))
    .kv(held_label, format!("{usdc} {s} на {cex}"))
    .kv("Наш лимит", miss.limit.normalize().to_string());
    // Решение 514: цифры проблемной карточки — как у «Сделка остановлена» (manual_rows.rs problem_figures).
    text = super::manual_rows::problem_figures(text, d.invested, d.provisional_usd, None);
    if got > Decimal::ZERO {
        text = text.kv("Уже получено", usd(got));
    }
    if let Some(v) = miss.value {
        text = text.kv("Остаток по курсу учёта", usd(v));
    }
    let id = object.to_string();
    ManualRecord {
        key: ManualRecord::key_of(kind, &id),
        kind,
        object_id: id.clone(),
        deal_id: d.id.clone(),
        venue: cex.clone(),
        text: text.reason(&full).id(&d.id).render(),
        reason: crate::notify::reason::short(&full),
        reason_full: full,
        holders: Vec::new(),
        buttons: vec![
            manual(&id, &format!("{usdc} {s}"), q, what),
            btn(
                "keep_usdc",
                "Оставить как USDC",
                A::KeepUsdc {
                    deal_id: id.clone(),
                },
                format!(
                    "Закрыть {what}: {usdc} {s} остаются на балансе {cex}, в итог — {q} по курсу учёта сейчас?"
                ),
                None,
                false,
            ),
            btn(
                "conv_mkt",
                "Конвертировать по рынку",
                A::ConvertMarket {
                    deal_id: id.clone(),
                },
                format!(
                    "Продать {usdc} {s} за {q} на {cex} по рынку (без нашего лимита) и закрыть {what} фактическим итогом?"
                ),
                None,
                false,
            ),
        ],
    }
}

/// «Сконвертировано вручную» — ввод полученной валюты учёта (экран — prompt, Telegram — ответ ForceReply).
/// Принимает: ключ объекта, остаток с символом («12.5 USDC»), валюту учёта, что закрывается. Ошибок нет.
fn manual(id: &str, rest: &str, q: &str, what: &str) -> ManualButton {
    ManualButton {
        code: "conv_man".into(),
        title: "Сконвертировано вручную".into(),
        action: A::ConvertedManually {
            deal_id: id.into(),
            usdt: String::new(),
        },
        confirm: format!("Закрыть {what}: за {rest} получено {{usdt}} {q} (ввод)?"),
        input: Some(format!(
            "Сколько {q} вы получили за {rest} ({what})? Закроется: уже полученное ботом плюс ваша сумма."
        )),
        disabled: None,
        quiet: true,
    }
}
