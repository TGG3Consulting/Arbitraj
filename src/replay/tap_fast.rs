//! Файл: replay/tap_fast.rs
//! Что делает: разбор строки файла окна в кадр БЕЗ serde_json::Value в горячем цикле прогона (15.12.2026): типизированный
//! разбор с заёмом строк (Cow). Результат РОВНО тот же, что `serde_json::from_str::<Value>(line)` + core/window_tap.rs
//! parse: быстрый путь берётся, только если все поля type/v/s/c/ns/t/h имеют ожидаемый тип и нет повторов ключей
//! (иначе ошибка разбора структуры) — тогда семантика совпадает поле в поле; любая другая строка (не JSON, не объект,
//! повтор ключа, ns дробью или больше i64, c не строкой и т.п.) идёт старым путём через Value + window_tap::parse.
//! Кто вызывает: replay/win_feed.rs, replay/win_scan.rs, replay/book_walk.rs, тесты (равенство со старым разбором).
//! От чего зависит: core/window_tap.rs (parse — запасной путь), gateway/tap.rs.
//! Настройки: нет.

use std::borrow::Cow;

use serde::Deserialize;

use crate::core::types::VenueId;
use crate::gateway::tap::{TapData, TapFrame, TapStream};

/// Поля строки кадра (остальные поля пропускаются, их синтаксис проверяется как у Value).
#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    v: Option<Cow<'a, str>>,
    #[serde(borrow)]
    s: Option<Cow<'a, str>>,
    #[serde(borrow)]
    c: Option<Cow<'a, str>>,
    ns: Option<i64>,
    #[serde(borrow)]
    t: Option<Cow<'a, str>>,
    #[serde(borrow)]
    h: Option<Cow<'a, str>>,
}

/// Что делает: кадр из строки файла окна. Возвращает: то же, что старый разбор (`old`). Ошибок нет (не кадр — None).
pub fn parse(line: &str) -> Option<TapFrame> {
    let Ok(l) = serde_json::from_str::<Line>(line) else {
        return old(line);
    };
    if l.kind != "f" {
        return None;
    }
    let data = match (l.t, l.h) {
        (Some(t), _) => TapData::Text(t.into_owned()),
        (_, Some(h)) => TapData::Binary(hex::decode(h.as_ref()).ok()?),
        _ => return None,
    };
    Some(TapFrame {
        venue: VenueId(l.v?.into_owned()),
        stream: match l.s?.as_ref() {
            "Book" => TapStream::Book,
            "Trades" => TapStream::Trades,
            "Diff" => TapStream::Diff,
            "Snapshot" => TapStream::Snapshot,
            _ => return None,
        },
        conn: l.c.map(Cow::into_owned).unwrap_or_default(),
        recv_ns: l.ns?,
        data,
    })
}

/// Что делает: старый разбор (Value + window_tap::parse) — запасной путь и эталон тестов. Ошибок нет.
pub fn old(line: &str) -> Option<TapFrame> {
    let v = serde_json::from_str::<serde_json::Value>(line).ok()?;
    crate::core::window_tap::parse(&v)
}
