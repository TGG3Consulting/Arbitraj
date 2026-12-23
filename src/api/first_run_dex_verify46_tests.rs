//! Файл: api/first_run_dex_verify46_tests.rs
//! Что проверяет: проверка 46 строк Arbitrum One с пометкой «требует проверки узлом» (решение 585, ч. 8):
//! 1. пометка снята ровно у строк, чей адрес стоит на странице самого протокола (verify46_sources.json), и источник
//!    строки — эта страница; остальные проверенные строки помечены;
//! 2. у строк без пометки запись узла сходится: код есть, пары называют фабрику, фабрика отдаёт эти пары, роутер со
//!    страницы протокола называет фабрику;
//! 3. хеши кода в настройках — из той же записи; хеш создания пары подтверждён адресами ВСЕХ пар (CREATE2).
//!
//! Записи: tests/data/first_run_dex_arbitrum/verify46_2026-12-23.json (tools/arbitrum_record/verify46.py, публичный узел,
//! хеш блока сверен на втором узле), verify46_sources.json. Кто вызывает: cargo test (модуль verify46 в
//! first_run_dex_arb_tests.rs). Моков нет.

use super::*;

const RECORD: &str =
    include_str!("../../tests/data/first_run_dex_arbitrum/verify46_2026-12-23.json");
const SOURCES: &str = include_str!("../../tests/data/first_run_dex_arbitrum/verify46_sources.json");

/// Значения настройки строки текстом (список или одно). Нет настройки — пусто.
fn texts(p: &Profile, name: &str) -> Vec<String> {
    match p.settings.get(name) {
        Some(Parameter::Text(t)) => vec![t.to_ascii_lowercase()],
        Some(Parameter::List(xs)) => xs.iter().map(|x| x.to_ascii_lowercase()).collect(),
        _ => Vec::new(),
    }
}

/// Все проверенные пулы сошлись ({checked, equal}).
fn whole(v: &Value) -> bool {
    v["checked"].as_u64().is_some_and(|n| n > 0) && v["checked"] == v["equal"]
}

#[test]
fn marks_follow_protocol_sources_and_the_recorded_links() {
    let record: Value = serde_json::from_str(RECORD).unwrap();
    let sources: Value = serde_json::from_str(SOURCES).unwrap();
    assert_eq!(record["block_hash"], record["second_node"]["block_hash"]);
    let rows = arbitrum();
    for (id, fact) in record["rows"].as_object().unwrap() {
        let p = rows.iter().find(|p| &p.id == id).unwrap();
        let page = &sources["rows"][id];
        assert_eq!(page.is_null(), p.source.contains(UNVERIFIED), "{id}");
        if page.is_null() {
            continue;
        }
        assert!(p.source.contains(page["url"].as_str().unwrap()), "{id}");
        let mut own = texts(p, "dex.factory");
        let factory = own.first().cloned();
        own.extend(texts(p, "dex.stable_pools"));
        assert_eq!(page["address"], own[0], "{id}");
        assert!(
            fact["contracts"][&own[0]]["bytes"].as_u64() > Some(0),
            "{id}"
        );
        let Some(factory) = factory else { continue };
        assert!(whole(&fact["factory_in_pool"]), "{id}: factory() пар");
        assert!(whole(&fact["pool_from_factory"]), "{id}: реестр фабрики");
        let router = &fact["official_router"];
        assert!(
            router.is_null() || router["factory"] == factory || router["address"] == factory,
            "{id}: роутер"
        );
    }
}

#[test]
fn code_hashes_come_from_the_record() {
    let record: Value = serde_json::from_str(RECORD).unwrap();
    let mut seen = 0;
    for p in arbitrum() {
        let fact = &record["rows"][&p.id];
        if fact.is_null() {
            continue;
        }
        for init in texts(p, "dex.pool_code_hashes") {
            assert!(whole(&fact["create2"]), "{}: адреса пар", p.id);
            assert!(!fact["create2"]["init"][&init].is_null(), "{} {init}", p.id);
            seen += 1;
        }
        let factory = texts(p, "dex.factory").pop().unwrap_or_default();
        for (name, want) in [
            ("dex.factory_runtime_hash", &fact["contracts"][&factory]),
            ("dex.router_runtime_hash", &fact["official_router"]),
            ("dex.fraxswap_router_hash", &fact["official_router"]),
        ] {
            for hash in texts(p, name) {
                assert_eq!(want["keccak256"], hash, "{} {name}", p.id);
                seen += 1;
            }
        }
    }
    assert!(seen > 0);
}
