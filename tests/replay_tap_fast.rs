//! Файл: tests/replay_tap_fast.rs
//! Что проверяет: типизированный разбор строки окна (src/replay/tap_fast.rs parse) даёт РОВНО тот же кадр, что старый
//! (serde_json::Value + core/window_tap.rs parse), на каждом кадре: строки окна собраны window_tap::line (как пишет бот)
//! из реально записанных сообщений BingX (tests/data/bingx/ws_spot_2026-10-23.jsonl) — текстом и двоичным (hex), все
//! потоки; плюс края: не JSON, не объект, повтор ключа, ns дробью/строкой/больше i64, c числом, t null, плохой hex,
//! экранирование, лишние поля, точка DEX. Сравнение — Debug-текст кадра (или None) байт в байт.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay::tap_fast, arb::core::window_tap, arb::gateway::tap.

use arb::core::types::VenueId;
use arb::gateway::tap::{TapData, TapFrame, TapStream};
use arb::replay::tap_fast::{old, parse};
use serde_json::Value;

fn same(line: &str) {
    assert_eq!(
        format!("{:?}", parse(line)),
        format!("{:?}", old(line)),
        "строка: {line}"
    );
}

#[test]
fn recorded_frames_equal_old_parse() {
    let text = std::fs::read_to_string("tests/data/bingx/ws_spot_2026-10-23.jsonl").unwrap();
    let streams = [
        TapStream::Book,
        TapStream::Trades,
        TapStream::Diff,
        TapStream::Snapshot,
    ];
    let mut n = 0;
    for (i, l) in text.lines().enumerate() {
        let m = serde_json::from_str::<Value>(l).unwrap()["m"]
            .as_str()
            .unwrap()
            .to_string();
        for (k, data) in [
            TapData::Text(m.clone()),
            TapData::Binary(m.clone().into_bytes()),
        ]
        .into_iter()
        .enumerate()
        {
            let f = TapFrame {
                venue: VenueId(if k == 0 { "bingx" } else { "mexc" }.into()),
                stream: streams[i % 4],
                conn: format!("c{i}"),
                recv_ns: 1_760_000_000_000_000_000 + i as i64,
                data,
            };
            let line = arb::core::window_tap::line(&f).to_string();
            assert!(parse(&line).is_some());
            same(&line);
            n += 1;
        }
    }
    assert!(n > 10, "кадров {n}");
}

#[test]
fn edge_lines_equal_old_parse() {
    for l in [
        "",
        "not json",
        "[1,2]",
        "{}",
        r#"{"type":"f"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":5,"t":"a"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","ns":5,"t":"a"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":7,"ns":5,"t":"a"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":5.0,"t":"a"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":"5","t":"a"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":18446744073709551615,"t":"a"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":-5,"t":null,"h":"0aff"}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":5,"h":"zz"}"#,
        r#"{"type":"f","v":"bingx","s":"Bad","c":"x","ns":5,"t":"a"}"#,
        r#"{"type":"f","v":"bingx","v":"mexc","s":"Book","c":"x","ns":5,"t":"a"}"#,
        r#"{"type":"f","v":"b\"xA","s":"Diff","c":"x","ns":5,"t":"q\n\"z\""}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":5,"t":"a","extra":{"k":[1,2,{"z":null}]}}"#,
        r#"{"type":"f","v":"bingx","s":"Book","c":"x","ns":5,"t":"a"} x"#,
        r#"{"type":"dex","point":{"at":"2026-12-01T00:00:00Z"}}"#,
        r#"{"type":1,"v":"bingx"}"#,
        r#"{"type":"f","v":null,"s":"Book","c":"x","ns":5,"t":"a"}"#,
    ] {
        same(l);
    }
}
