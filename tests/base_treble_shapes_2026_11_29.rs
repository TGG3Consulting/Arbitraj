//! Файл: tests/base_treble_shapes_2026_11_29.rs
//! Что делает: записи узла Base по пулам Treble.
//! 1) scripts/record_base_treble_shapes_2026-11-29.py, блок 63 569 121 — полный реестр пулов Treble Spot (фабрика
//!    0xac90…a4e7) и Treble V4 (0x6e60…0a31) и шаги проверки формы по каждому пулу: Treble V4 — 35 пулов, все проходят;
//!    Treble Spot — 176 пулов, 70 проходят (AlgebraLimitOrderPlugin из реестра dex.plugin_factory, флаги 0xd7),
//!    106 — плагин не из этого реестра (флаги 0xc1 или 0xc3, без limitOrderManager / getSecurityRegistry). Фабрика
//!    пулов отвечает defaultPluginFactory() = 0xf170…e293 — BasePluginV1Factory из официального списка контрактов
//!    TrebleSwap (docs.algebra.finance, Integral 1.2). У одного пула эта запись дала пустой eth_getCode плагина —
//!    сбой ответа узла: запись 2) на следующем блоке читает его код (16 990 байт).
//! 2) scripts/record_base_treble_legacy_plugins_2026-11-29.py, блок 63 572 999 — все 106 плагинов зарегистрированы в
//!    0xf170…e293 (pluginByPool), её algebraFactory() — фабрика Treble Spot, код 22 124 байт с хешем, который задаётся
//!    в dex.legacy_plugin_factory; у плагинов есть код, pool() = пул, getCurrentFee() = fee() пула, incentive() = 0 —
//!    форма, которую принимает pools/treble_spot_legacy.rs.
//!
//! Кто вызывает: cargo test. От чего зависит: записи tests/data выше, flate2.

use flate2::read::GzDecoder;
use serde_json::Value;

fn gz(raw: &[u8]) -> Value {
    serde_json::from_reader(GzDecoder::new(raw)).unwrap()
}

#[test]
fn treble_v4_pools_all_pass_their_form() {
    let d = gz(include_bytes!("data/base_treble_shapes_2026-11-29.json.gz"));
    let pools = d["treble-v4"]["pools"].as_array().unwrap();
    assert_eq!(pools.len(), 35);
    assert!(
        pools
            .iter()
            .all(|r| r["mismatch"].as_array().unwrap().is_empty())
    );
}

#[test]
fn treble_spot_split_by_plugin_form() {
    let d = gz(include_bytes!("data/base_treble_shapes_2026-11-29.json.gz"));
    let pools = d["treble-spot"]["pools"].as_array().unwrap();
    assert_eq!(pools.len(), 176);
    let flags = |r: &Value| r["globalState"][3].as_u64().unwrap();
    let pass: Vec<_> = pools
        .iter()
        .filter(|r| r["mismatch"].as_array().unwrap().is_empty())
        .collect();
    assert_eq!(pass.len(), 70);
    assert!(pass.iter().all(|r| flags(r) == 0xd7));
    let other: Vec<_> = pools
        .iter()
        .filter(|r| !r["mismatch"].as_array().unwrap().is_empty())
        .collect();
    assert_eq!(other.len(), 106);
    for r in &other {
        assert!(matches!(flags(r), 0xc1 | 0xc3), "{}", r["pool"]);
        assert_ne!(r["registry.pluginByPool"], r["plugin"]);
        assert_eq!(
            r["factory.defaultPluginFactory"],
            "0xf170b16f27cf5bafe4bb95985c2bd029a718e293"
        );
    }
}

#[test]
fn treble_spot_legacy_plugins_are_bound_to_the_default_plugin_factory() {
    let shapes = gz(include_bytes!("data/base_treble_shapes_2026-11-29.json.gz"));
    let d = gz(include_bytes!(
        "data/base_treble_legacy_plugins_2026-11-29.json.gz"
    ));
    let factory = &shapes["treble-spot"]["profile"]["dex.factory"];
    assert_eq!(
        d["defaultPluginFactory"],
        "0xf170b16f27cf5bafe4bb95985c2bd029a718e293"
    );
    assert_eq!(&d["pluginFactory.algebraFactory"], factory);
    assert_eq!(
        d["pluginFactory.code"]["hash"],
        "0x7fc6c3a0828cb9fbde26425a03456a6ef30185c2c4c6dd2df04bb779e480effe"
    );
    let rows = d["pools"].as_array().unwrap();
    assert_eq!(rows.len(), 106);
    for r in rows {
        assert_eq!(r["pluginFactory.pluginByPool"], r["plugin"]);
        assert_eq!(r["plugin.pool"], r["pool"]);
        assert_ne!(r["plugin.code"]["size"], 0);
        assert_eq!(r["plugin.getCurrentFee"], r["pool.fee"]);
        assert_eq!(
            r["plugin.incentive"],
            "0x0000000000000000000000000000000000000000"
        );
        assert!(matches!(
            r["pool.globalState"][3].as_u64().unwrap(),
            0xc1 | 0xc3
        ));
    }
}
