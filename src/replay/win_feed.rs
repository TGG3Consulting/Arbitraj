//! Файл: replay/win_feed.rs
//! Что делает: одна строка файла окна для потокового стакана (win_walk.rs Stream): лёгкий разбор (тип и биржа —
//! заём строки, без выделения памяти) отсекает не-кадры и кадры бирж без запросов; кадр запрашиваемой биржи
//! применяется сразу или ждёт в очереди биржи (правило — шапка win_walk.rs). Вынесено из win_walk.rs 14.12.2026
//! (размер файла), логика та же.
//! Разбор кадра — replay/tap_fast.rs (без serde_json::Value, тот же кадр, что window_tap::parse; 15.12.2026).
//! Кто вызывает: replay/win_walk.rs.
//! От чего зависит: replay/book_walk.rs (Frame), replay/win_walk.rs (Lane), core/window_tap.rs.
//! Настройки: нет.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::Deserialize;

use crate::core::types::VenueId;
use crate::core::window_at::Decode;
use crate::gateway::tap::TapStream;

use super::book_walk::Frame;
use super::win_walk::Lane;

/// Лёгкий разбор строки: тип и биржа (чтобы не разбирать целиком кадры бирж без запросов). Заём строки.
#[derive(Deserialize)]
struct Env<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    v: Option<Cow<'a, str>>,
}

/// Одна строка файла: кадр запрашиваемой биржи — применить или в очередь. Текущий запрос (биржа, момент) — для него
/// кадр раньше момента применяется сразу. Ошибок нет.
pub(super) fn feed(
    lanes: &mut HashMap<VenueId, Lane>,
    decode: Decode<'_>,
    line: &str,
    cur: &VenueId,
    cur_ns: i64,
) {
    // Лёгкий разбор отсекает строки не-кадры и кадры бирж без запросов; не разобрался — полный разбор.
    if let Ok(e) = serde_json::from_str::<Env>(line) {
        let ours = e.v.is_some_and(|x| lanes.keys().any(|k| k.0 == *x));
        if e.kind != "f" || !ours {
            return;
        }
    }
    let Some(f) = super::tap_fast::parse(line) else {
        return;
    };
    if f.stream == TapStream::Trades {
        return;
    }
    let Some(l) = lanes.get_mut(&f.venue) else {
        return;
    };
    let limit = if &f.venue == cur {
        Some(cur_ns)
    } else {
        l.next_q()
    };
    let Some(q) = limit else {
        return; // запросов биржи больше нет — кадр не нужен
    };
    let fr = Frame {
        stream: f.stream,
        recv_ns: f.recv_ns,
        data: f.data,
    };
    if l.pending.is_empty() && fr.recv_ns < q {
        l.apply(&f.venue, &fr, decode);
    } else {
        l.pending.push_back(fr);
    }
}
