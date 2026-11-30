//! Файл: core/settlement_convert_record.rs.
//! Что делает: запись экрана «Ручное управление» (и та же запись в Telegram — решение 156) для сделки денежного круга,
//! чья конверсия USDC → USDT не прошла по нашей цене (решение владельца 30.11.2026, T-SETTLE-IOC;
//! settlement_convert_miss.rs). Три кнопки: «Сконвертировано вручную» (ввод суммы USDT), «Оставить как USDC»,
//! «Конвертировать по рынку». Кнопок продажи монеты («Продать сейчас», «Продать и перегнать», «Продано вручную») у этой
//! записи нет — монеты в ней нет, ждут решения деньги (USDC на бирже); без «Продать и перегнать» нет и «Запроса цены»
//! (notify/price_query.rs eligible).
//! Кто вызывает: core/manual_feed.rs (halted_record).
//! От чего зависит: settlement_convert_miss.rs (Miss), manual_rows.rs (btn, when), deal_card.rs, notify/human.rs.
//! Настройки: нет.

use crate::core::types::{ManualAction as A, ManualButton, ManualRecord, RecordKind};
use crate::notify::human::{Msg, STOP, usd};

use super::deal::Deal;
use super::manual_rows::btn;
use super::settlement_convert_miss::Miss;

/// Что делает: запись остановленной сделки «конверсия не прошла». Принимает: сделку, её отметку, причину (последняя
/// запись хронологии). Возвращает: запись с тремя кнопками. Ошибок нет.
pub fn record(d: &Deal, miss: &Miss, full: String) -> ManualRecord {
    let id = d.id.clone();
    let (cex, s, q) = (&miss.venue, &miss.symbol, &miss.quote);
    let usdc = miss.usdc.normalize();
    let mut text = Msg::new(
        STOP,
        format!("Конверсия {s} → {q} не прошла — ждёт решения"),
    )
    .card(super::deal_card::card(d))
    .kv("Вложено", usd(d.invested))
    .kv("Остаток на бирже", format!("{usdc} {s} на {cex}"))
    .kv("Наш лимит", miss.limit.normalize().to_string());
    if d.proceeds > rust_decimal::Decimal::ZERO {
        text = text.kv("Уже получено", usd(d.proceeds));
    }
    if let Some(v) = miss.value {
        text = text.kv("Остаток по курсу учёта", usd(v));
    }
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::Halted, &id),
        kind: RecordKind::Halted,
        object_id: id.clone(),
        deal_id: id.clone(),
        venue: cex.clone(),
        text: text.reason(&full).id(&id).render(),
        reason: crate::notify::reason::short(&full),
        reason_full: full,
        holders: Vec::new(),
        buttons: vec![
            manual(&id, &format!("{usdc} {s}"), q),
            btn(
                "keep_usdc",
                "Оставить как USDC",
                A::KeepUsdc {
                    deal_id: id.clone(),
                },
                format!(
                    "Закрыть сделку {id}: {usdc} {s} остаются на балансе {cex}, в итог — {q} по курсу учёта сейчас?"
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
                    "Продать {usdc} {s} за {q} на {cex} по рынку (без нашего лимита) и закрыть сделку {id} фактическим итогом?"
                ),
                None,
                false,
            ),
        ],
    }
}

/// «Сконвертировано вручную» — ввод полученной валюты учёта (экран — prompt, Telegram — ответ ForceReply).
/// Принимает: id сделки, остаток с символом («12.5 USDC»), валюту учёта. Ошибок нет.
fn manual(id: &str, rest: &str, q: &str) -> ManualButton {
    ManualButton {
        code: "conv_man".into(),
        title: "Сконвертировано вручную".into(),
        action: A::ConvertedManually {
            deal_id: id.into(),
            usdt: String::new(),
        },
        confirm: format!("Закрыть сделку {id}: за {rest} получено {{usdt}} {q} (ввод)?"),
        input: Some(format!(
            "Сколько {q} вы получили за {rest} сделки {id}? Сделка закроется: уже полученное ботом плюс ваша сумма."
        )),
        disabled: None,
        quiet: true,
    }
}
