//! Файл: tests/bsc_dex_indexer_gap_scan.rs
//! Что делает: аудит pools g–o, п. 5 — pools/indexer_gap.rs outside: список DEX сети у индексатора не получен
//! (dexes_at пуст — так было на Base: у GeckoTerminal исчерпан лимит ключа) — при index.factory_scan = да свои
//! источники решения 482 включаются (Some(true)), без него — как раньше (None); список получен — по списку, настройка
//! не влияет. Данных площадки в тесте нет — только факт конфигурации (настройка и снимок справочника).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::indexer_gap, directory (Snap), tests/native_common.

mod native_common;

use chrono::Utc;
use serde_json::json;

use arb::core::types::IndexerDex;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::indexer_gap::{outside, why_not};

#[tokio::test]
async fn own_sources_without_indexer_list_when_factory_scan() {
    let c = native_common::ctx("indexer-gap-scan").await;
    let key = "swapline-v1";
    // Список не получен, поиск по фабрикам не включён — не знаем, не меняем.
    assert_eq!(outside(&c, key), None);
    assert!(why_not(key, None).contains("index.factory_scan"));
    let s = Scope::Venue(c.place.id.to_string());
    c.settings
        .set("index.factory_scan", s.clone(), Some(json!(true)), "тест")
        .await
        .unwrap();
    // Список не получен, поиск по фабрикам включён — свои источники полностью.
    assert_eq!(outside(&c, key), Some(true));
    // Список получен: DEX в нём — пулы даёт индексатор; нет — свои источники (настройка не влияет).
    c.index.with(|snap| {
        snap.dexes = vec![IndexerDex {
            id: key.into(),
            name: "Swapline".into(),
        }];
        snap.dexes_at = Some(Utc::now());
    });
    assert_eq!(outside(&c, key), Some(false));
    assert_eq!(outside(&c, "metric-arbitrum"), Some(true));
    c.settings
        .set("index.factory_scan", s, Some(json!(false)), "тест")
        .await
        .unwrap();
    assert_eq!(outside(&c, key), Some(false));
}
