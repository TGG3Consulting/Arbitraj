//! Файл: api/first_run_dex_verify46_tests.rs
//! Что проверяет: проверка 46 строк Arbitrum One с пометкой «требует проверки узлом» (решение 585, ч. 9):
//! 1. пометка снята ровно у строк, чей адрес (или роутер, назвавший эту фабрику) стоит на странице самого протокола
//!    (verify46_sources.json), и источник строки — эта страница; остальные проверенные строки помечены;
//! 2. у строк без пометки запись узла сходится: код есть, пары называют фабрику, фабрика отдаёт эти пары, роутер со
//!    страницы протокола называет фабрику;
//! 3. хеши кода в настройках — из той же записи; хеш создания пары подтверждён адресами ВСЕХ пар (CREATE2);
//! 4. уровень 100 в dex.v3_fee_tiers Uniswap V3 и Rubicon CLMM — включён у фабрики (запись feeAmountTickSpacing).
//!
//! Записи: tests/data/first_run_dex_arbitrum/verify46_2026-12-23.json (tools/arbitrum_record/verify46.py, публичный узел,
//! хеш блока сверен на втором узле), verify46_sources.json, arbitrum_facts_2026-12-23/raw_rpc.json.
//! Кто вызывает: cargo test (модуль verify46 в first_run_dex_arb_tests.rs). Моков нет.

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
        if page["address"].is_null() {
            // На странице — только роутер: в записи узла он назвал эту фабрику (routers — ровно такие отправители).
            let router = page["router"].as_str().unwrap();
            assert!(fact["routers"][router].is_object(), "{id}: роутер");
        } else {
            assert_eq!(page["address"], own[0], "{id}");
        }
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

/// Сайт OreoSwap рвёт соединения: дословный фрагмент его файла с адресом фабрики лежит рядом с хешем всего файла.
#[test]
fn oreoswap_page_fragment_names_the_factory() {
    let page: Value = serde_json::from_str(include_str!(
        "../../tests/data/first_run_dex_arbitrum/oreoswap_main_2026-12-23.json"
    ))
    .unwrap();
    let sources: Value = serde_json::from_str(SOURCES).unwrap();
    let row = &sources["rows"]["oreoswap"];
    assert_eq!((&page["url"], &page["sha256"]), (&row["url"], &row["sha256"]));
    let found = page["fragment"].as_str().unwrap().to_ascii_lowercase();
    assert!(found.contains("mainnet=42161") && found.contains(row["address"].as_str().unwrap()));
}

#[test]
fn fee_tier_100_is_enabled_in_recorded_factories() {
    let calls: Value = serde_json::from_str(include_str!(
        "../../tests/data/arbitrum_facts_2026-12-23/raw_rpc.json"
    ))
    .unwrap();
    // feeAmountTickSpacing(uint24): селектор 0x22afcccb, аргумент 100.
    let input = format!("0x22afcccb{:064x}", 100);
    for id in ["uniswap_v3_arbitrum", "rubicon-clmm-arbitrum"] {
        let p = arbitrum().into_iter().find(|p| p.id == id).unwrap();
        assert!(texts(p, "dex.v3_fee_tiers").contains(&"100".to_string()));
        let factory = texts(p, "dex.factory").pop().unwrap();
        let call = calls.as_array().unwrap().iter().find(|c| {
            let ask = &c["params"][0];
            ask["input"] == input
                && ask["to"].as_str().map(str::to_ascii_lowercase) == Some(factory.clone())
        });
        let spacing = call.unwrap()["result"].as_str().unwrap();
        assert_eq!(spacing, format!("0x{:064x}", 1), "{id}");
    }
}
