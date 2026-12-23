//! Файл: venues/bsc_dex/pools/kind_chain_live_tests.rs
//! Что проверяет: решение 585 (П1) — живые сети 56, 8453, 1 пометка справочника не меняет:
//! 1. помеченных строк у них нет, выбор варианта solidly_v1 прежний (с помеченными и без них — одно и то же);
//! 2. все строки 1 и 8453 и DEX BSC (id — запись GeckoTerminal 24.10.2026, виды — весь каталог, парами): classify даёт то же,
//!    что подключение без проверки пометки (configured_ready — прежнее тело classify).
//!
//! Кто вызывает: cargo test (модуль live в kind_chain_tests.rs). От чего зависит: kind_chain_tests.rs. Моков нет.

use super::super::super::families::Family;
use super::*;
use crate::settings::catalog::dex::DEX_KINDS;

/// Итог для сравнения: тот же вид (записи Family — одна на сочетание) или тот же текст причины.
fn same(r: Result<&'static Family, String>) -> Result<*const Family, String> {
    r.map(std::ptr::from_ref)
}

#[test]
fn live_networks_have_no_marks_and_keep_the_solidly_choice() {
    let rows = rows();
    for chain in [1, 56, 8453] {
        assert!(
            !rows.marked.values().flatten().any(|c| *c == chain),
            "{chain}"
        );
        for kind in DEX_KINDS {
            assert_eq!(
                rows.has(chain, &[*kind], true),
                rows.has(chain, &[*kind], false),
                "{chain} {kind}"
            );
        }
    }
    assert!(rows.has(8453, &["solidly_v1"], false));
    assert!(!rows.has(56, &["solidly_v1"], true));
}

#[tokio::test]
async fn base_and_ethereum_rows_classify_as_before() {
    for chain in [1, 8453] {
        let mut taken = 0;
        // Своё хранилище на часть строк: каждая запись настройки копирует весь снимок.
        for rows in book(chain).chunks(25) {
            let ctx = market(chain).await;
            for row in rows {
                let key = enable(&ctx, row).await;
                let now = same(families::classify(&ctx, &key));
                assert_eq!(now, same(families::configured_ready(&ctx, &key)), "{key}");
                taken += usize::from(now.is_ok());
            }
        }
        assert!(
            taken > 0,
            "{chain}: ни одна строка не подключилась — сравнивались только отказы"
        );
    }
}

#[tokio::test]
async fn bsc_dexes_classify_as_before() {
    let raw: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/indexers_2026-10-24/arb_indexers_2026-10-24.json"
    ))
    .unwrap();
    let mut ids = Vec::new();
    for page in ["gt_dexes_bsc_p1", "gt_dexes_bsc_p2"] {
        let body: Value = serde_json::from_str(raw[page]["body"].as_str().unwrap()).unwrap();
        let data = body["data"].as_array().unwrap();
        ids.extend(data.iter().map(|d| id(d).to_string()));
    }
    // Id, помеченный в Arbitrum, в сети BSC — обычный: решает пара id + chainId.
    ids.extend(
        book(ARB)
            .iter()
            .filter(|r| is_marked(r))
            .map(|r| id(r).to_string()),
    );
    let ctx = market(56).await;
    // Каждый id и каждый вид каталога — хотя бы раз.
    let n = ids.len().max(DEX_KINDS.len());
    for (id, kind) in ids.iter().cycle().zip(DEX_KINDS.iter().cycle()).take(n) {
        let key = key_of(id, ctx.dex_suffix().unwrap().as_deref());
        let scope = Scope::Dex(key.clone());
        set(&ctx, "dex.pool_enabled", scope.clone(), json!(true)).await;
        set(&ctx, "dex.kind", scope, json!(kind)).await;
        let now = same(families::classify(&ctx, &key));
        assert_eq!(
            now,
            same(families::configured_ready(&ctx, &key)),
            "{key} {kind}"
        );
    }
}
