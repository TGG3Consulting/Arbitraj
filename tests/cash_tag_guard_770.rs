//! Файл: tests/cash_tag_guard_770.rs
//! Что делает: сторож решения 770 — подпись валюты пары (Cash::Named) ставит одна функция: settings/venue_quotes.rs label. Она
//! сверяет тикер с основной валютой биржи (tag — ещё и со списком); подпись в обход неё могла бы дать «USDC» бирже, где USDC —
//! основная, и та же пара получила бы два имени. Чтение подписи в match не считается. Плюс сама функция на настоящем хранилище настроек.
//! Кто вызывает: cargo test. От чего зависит: guard_770_common, t198_common (ядро на SQLite). Моков нет. Настройки: ставит тест.

mod guard_770_common;
mod t198_common;

use arb::core::quotes;
use arb::core::types::{Cash, VenueId};
use arb::settings::read::At;
use arb::settings::scope::Scope;
use arb::settings::venue_quotes;
use guard_770_common::{check_reading, code, sources};
use serde_json::json;

/// Кому можно создавать подпись: функция настроек и разбор записи.
const MAKERS: [(&str, &str); 2] = [("src/core/types/cash.rs", "deserialize"), ("src/settings/venue_quotes.rs", "label")];

/// Места, где подпись создаётся: имя функции. Ветка match («Cash::Named(t) =>») и шаблон if let — чтение.
fn makers(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in code(text) {
        for (i, m) in line.text.match_indices("Cash::Named(") {
            let after = &line.text[i + m.len()..];
            let read = after.contains("=>") || line.text[..i].trim_end().ends_with("let") || line.text[..i].contains("matches!(");
            if !read {
                out.push(line.function.clone());
            }
        }
    }
    out
}

#[test]
fn only_settings_name_a_currency() {
    let mut got = vec![];
    for (rel, text) in sources() {
        got.extend(makers(&text).into_iter().map(|f| (rel.clone(), f)));
    }
    let want: Vec<_> = MAKERS.iter().map(|(f, n)| (f.to_string(), n.to_string())).collect();
    assert_eq!(got, want, "подпись валюты мимо venue_quotes::label");
}

#[test]
fn guard_sees_a_bypass() {
    check_reading();
    let text = "fn a() {\n    let c = Cash::Named(t.into());\n    match c {\n        Cash::Named(t) => 1,\n    }\n    if let Cash::Named(t) = c {}\n}\n";
    assert_eq!(makers(text), ["a"]);
}

/// Пока список из одной: основная — Base, другой тикер — отказ, а не молча основная.
#[tokio::test]
async fn tag_knows_only_the_base_currency() {
    let core = t198_common::start("770-tag").await;
    let s = &core.inner.deps.settings;
    let at = At { venue: Some("mexc"), coin: None };
    assert!(venue_quotes::tag(s, at, "USDT").is_err(), "валюта не задана");
    assert!(quotes::known(&core, &VenueId("mexc".into())).is_empty());
    s.set("venue.quote_asset", Scope::Venue("mexc".into()), Some(json!("USDT")), "тест").await.unwrap();
    assert_eq!(venue_quotes::tag(s, at, "USDT").unwrap(), Cash::Base);
    let why = venue_quotes::tag(s, at, "USDC").unwrap_err();
    assert!(why.contains("USDC") && why.contains("USDT"), "{why}");
    assert_eq!(quotes::known(&core, &VenueId("mexc".into())), ["USDT"]);
    assert_eq!(venue_quotes::own(s, &VenueId("bingx".into())), None);
}
