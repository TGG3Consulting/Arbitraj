//! Файл: tests/base_algebra_forms_2026_11_28.rs
//! Что делает: проверяет на записи узла Base (блок 63576597, scripts/record_base_algebra_forms_2026-11-28.py) формы
//! плагинов Nami и QuickSwap V4, которые раньше отклонялись:
//! - QuickSwap V4: плагин без beacon (AlgebraBasePluginV1) — нормализованный код всех таких плагинов равен
//!   dex.plugin_direct_hashes профиля, флаги BEFORE_SWAP | DYNAMIC_FEE, fee() = getCurrentFee(); математика Integral с
//!   комиссией fee() совпадает с QuoterV2 QuickSwap на всех суммах обеих сторон (и у прокси с beacon);
//! - Nami: новая реализация beacon и extension основной формы, форма AntiSniper (dex.nami_plugin_forms) с выключенным
//!   сбором, порт комиссии _swapFee (nami_fee.rs) равен swapFee() плагина и не меняется на записанных 60 секундах
//!   сегментов источника, математика с этой комиссией совпадает с квотером Nami.
//! - Treble Spot: плагин вне реестра — та же общая форма (base_plugin_direct.rs).
//!
//! Кто вызывает: cargo test. От чего зависит: config/first_run_dex.json, tests/data/base_algebra_forms_2026-11-28.json.gz,
//! tests/data/base_algebra_treble_forms_2026-11-28.json.gz.

use alloy_primitives::{Address, B256, Bytes, U256};
use arb::venues::bsc_dex::{
    math::swap_algebra::{self, AlgebraState, NextTick},
    pools::{
        base_plugin_direct::{swap_fee as direct_fee, template},
        load_algebra_integral::window,
        nami_fee::{Params, swap_fee},
        nami_forms::{anti_sniper_off, parse},
        ticks::{TickData, TickMap},
    },
};
use serde_json::Value;
use std::collections::BTreeMap;

fn record() -> Value {
    let raw = include_bytes!("data/base_algebra_forms_2026-11-28.json.gz");
    serde_json::from_reader(flate2::read::GzDecoder::new(&raw[..])).unwrap()
}

fn profile(id: &str) -> Value {
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    rows.into_iter()
        .find(|p| p["chain_id"] == 8453 && p["id"] == id)
        .unwrap()["settings"]
        .clone()
}

fn n(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

fn u(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

/// Карта тиков записи: только тики с ликвидностью, слова — правилом кода (load_algebra_integral::window).
fn map(w: &Value) -> TickMap {
    let ticks: BTreeMap<i32, TickData> = w["ticks"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, t)| t["gross"] != "0")
        .map(|(i, t)| {
            let tick = TickData {
                gross: t["gross"].as_str().unwrap().parse().unwrap(),
                net: t["net"].as_str().unwrap().parse().unwrap(),
            };
            (i.parse().unwrap(), tick)
        })
        .collect();
    let words = window(
        w["down"].as_i64().unwrap() as i32,
        w["up"].as_i64().unwrap() as i32,
    )
    .unwrap();
    TickMap {
        spacing: 1,
        ticks: ticks.into(),
        words,
    }
}

/// Все суммы пула: расчёт по записанному состоянию с комиссией `fee` равен ответу квотера. Возвращает число сумм.
fn quotes_match(r: &Value, fee: u32) -> usize {
    let ticks = map(&r["window"]);
    let gs = &r["globalState"];
    let state = AlgebraState {
        sqrt_price: n(&gs[0]),
        tick: gs[1].as_i64().unwrap() as i32,
        liquidity: r["liquidity"].as_str().unwrap().parse().unwrap(),
        fee,
        ticks: &ticks,
        next: NextTick::Linked,
    };
    let mut count = 0;
    for c in r["cases"].as_array().unwrap() {
        let zfo = c["source"] == r["token0"];
        let got = swap_algebra::swap(&state, zfo, true, n(&c["dx"])).unwrap();
        // QuoterV2 QuickSwap отдаёт и израсходованный вход: меньше суммы — ликвидность пула кончилась до суммы.
        let quote = c["quote"].as_array().unwrap();
        if quote.len() == 6 && n(&quote[1]) != n(&c["dx"]) {
            assert!(!got.complete, "{} {}", r["pool"], c["dx"]);
            assert_eq!(got.amount_in, n(&quote[1]), "{}", r["pool"]);
        } else {
            assert!(got.complete, "{} {}", r["pool"], c["dx"]);
            assert_eq!(got.amount_in, n(&c["dx"]), "{}", r["pool"]);
        }
        assert_eq!(
            got.amount_out,
            n(&c["quote"][0]),
            "{} {} {}",
            r["pool"],
            c["source"],
            c["dx"]
        );
        count += 1;
    }
    count
}

#[test]
fn quickswap_plugins_without_beacon_share_verified_code_and_match_quoter() {
    let d = record();
    let p = profile("quickswap-v4-base");
    let expected: B256 = p["dex.plugin_direct_hashes"][0]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        (
            d["chain_id"].as_u64(),
            d["block_hash"] == d["block_hash_after"]
        ),
        (Some(8453), true)
    );
    let (mut direct, mut beacon, mut direct_cases, mut beacon_cases) = (0, 0, 0, 0);
    for r in d["quickswap"].as_array().unwrap() {
        let pool: Address = r["pool"].as_str().unwrap().parse().unwrap();
        let fee = u(&r["pool.fee"]);
        assert_eq!(r["plugin.getCurrentFee"].as_u64(), Some(fee), "{pool}");
        assert_eq!(r["factory.poolByPair"], r["pool"]);
        let flags = u(&r["globalState"][3]);
        assert_eq!(flags & 0x81, 0x81, "{pool}: BEFORE_SWAP | DYNAMIC_FEE");
        if r["plugin.code_len"] == 16215 {
            // Комиссия формы без реестра — ответ beforeSwap от имени пула (base_plugin_direct.rs), не view fee().
            let before = &r["plugin.beforeSwap"];
            let cfg = &r["plugin.feeConfig"];
            let fee = direct_fee(
                u(&before[1]) as u32,
                u(&before[2]) as u32,
                (u(&cfg[0]) as u16, u(&cfg[1]) as u16, u(&cfg[6]) as u16),
            )
            .unwrap();
            assert_eq!(before[0], "0x029c1cb7", "{pool}: селектор beforeSwap");
            let cases = quotes_match(r, u32::from(fee));
            let code: Bytes = r["plugin.code"].as_str().unwrap().parse().unwrap();
            assert_eq!(template(&code, pool), Some(expected), "{pool}");
            assert_eq!(r["registry.pluginByPool"], format!("{:#x}", Address::ZERO));
            assert_eq!(r["plugin.pool"], r["pool"]);
            assert_eq!(r["source"], "match");
            assert_eq!(r["plugin.pool_push32"].as_array().unwrap().len(), 8);
            (direct, direct_cases) = (direct + 1, direct_cases + cases);
        } else {
            let cases = quotes_match(r, fee as u32);
            assert_eq!(r["plugin.template"], p["dex.plugin_runtime_hashes"][0]);
            assert_eq!(r["registry.pluginByPool"], r["plugin"]);
            (beacon, beacon_cases) = (beacon + 1, beacon_cases + cases);
        }
    }
    assert_eq!(
        (direct, direct_cases, beacon, beacon_cases),
        (21, 84, 14, 56)
    );
    let src = &d["sources"]["0x27535ce4c080e7ee8c23dd413f5b911fc43c2848"];
    assert_eq!(
        (src["name"].as_str(), src["runtimeMatch"].as_str()),
        (Some("AlgebraBasePluginV1"), Some("match"))
    );
}

fn params(r: &Value) -> Params {
    let b = &r["feeBounds"];
    let o = &r["feeOverride"];
    let fees: Vec<u16> = r["segmentFees"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| u(x) as u16)
        .collect();
    Params {
        base_fee: u(&r["feeConfig"][6]) as u16,
        source_enabled: r["feeSource"][1].as_bool().unwrap(),
        floor: u(&b[0]) as u16,
        cap: u(&b[1]) as u16,
        premium: [u(&b[2]) as u16, u(&b[3]) as u16],
        decay_window: u(&b[4]) as u32,
        fee_override: [u(&o[0]) as u16, u(&o[1]) as u16],
        expires_at: u(&o[2]),
        max_discount_bps: u(&b[5]) as u16,
        segment_fees: fees.try_into().unwrap(),
    }
}

#[test]
fn nami_forms_fee_port_and_quotes_match_recorded_base_state() {
    let d = record();
    let p = profile("nami");
    let ts = u(&d["timestamp"]);
    let hashes = p["dex.plugin_runtime_hashes"].as_array().unwrap();
    let alt = parse(p["dex.nami_plugin_forms"][0].as_str().unwrap()).unwrap();
    assert!(alt.anti_sniper);
    let (mut main, mut other, mut timed, mut cases) = (0, 0, 0, 0);
    for r in d["nami"].as_array().unwrap() {
        let pool = r["pool"].as_str().unwrap();
        assert_eq!(r["globalState"][3], 195, "{pool}");
        assert_eq!(
            (
                r["proxy_template"] == hashes[0],
                r["proxy_pool_at_offset"].as_bool()
            ),
            (true, Some(true))
        );
        assert_eq!(
            (r["plugin.pool"].as_str(), r["factory.poolByPair"].as_str()),
            (Some(pool), Some(pool))
        );
        assert_eq!(r["registry.pluginByPool"], r["plugin"]);
        assert_eq!(r["registry.algebraFactory"], p["dex.factory"]);
        if r["registry"] == p["dex.plugin_factory"] {
            assert_eq!(r["beacon"], p["dex.plugin_beacon"]);
            assert_eq!(
                (&r["implementation"], &r["extension"]),
                (&p["dex.plugin_implementation"], &p["dex.plugin_extension"])
            );
            assert_eq!(
                (&r["implementation_hash"], &r["extension_hash"]),
                (&hashes[1], &hashes[2])
            );
            main += 1;
        } else {
            let s = |k: &str| r[k].as_str().unwrap().parse::<Address>().unwrap();
            let h = |k: &str| r[k].as_str().unwrap().parse::<B256>().unwrap();
            assert_eq!(
                (
                    s("registry"),
                    s("beacon"),
                    s("implementation"),
                    s("extension")
                ),
                (alt.registry, alt.beacon, alt.implementation, alt.extension)
            );
            assert_eq!(
                (h("implementation_hash"), h("extension_hash")),
                (alt.implementation_hash, alt.extension_hash)
            );
            let g = &r["antiSniperConfig"];
            assert!(u(&g[2]) > 0, "сбор настроен, но выключен по времени");
            assert!(anti_sniper_off(
                u(&g[2]) as u32,
                u(&g[1]) as u32,
                u(&r["startTimestamp"]),
                ts
            ));
            other += 1;
        }
        let fee = params(r);
        let sides = (u(&r["swapFee"][0]) as u16, u(&r["swapFee"][1]) as u16);
        assert_eq!(sides.0, sides.1);
        let mut seen = 0;
        if fee.source_enabled {
            assert_eq!(r["source_hash"], p["dex.fee_source_runtime_hashes"][0]);
            for t in ts..=ts + u(&d["horizon"]) {
                let s = &r["segments"][t.to_string()];
                let seg = (u(&s[0]) as u8, u(&s[1]) as u8, u(&s[2]) as u16);
                for side in [true, false] {
                    assert_eq!(
                        swap_fee(&fee, Some(seg), t, side),
                        Some(sides.0),
                        "{pool} {t}"
                    );
                }
                seen += 1;
            }
            timed += 1;
        } else {
            assert_eq!(swap_fee(&fee, None, ts, true), Some(sides.0), "{pool}");
        }
        assert!(seen == 0 || seen == 61);
        cases += quotes_match(r, u32::from(sides.0));
    }
    assert_eq!((main, other, timed, cases), (19, 2, 6, 52));
    for (a, name) in [
        (
            "0x1dec404fd7431b2a05b9c57600e44f2969a8cf2e",
            "NamiPluginV1Diamond",
        ),
        (
            "0x3c39da2fa3c0319e7bef3b556a2e2bf3bd1c33b1",
            "NamiPluginV1Extension",
        ),
        (
            "0x5438f824dafcd2436020c880a9e0222617e29f80",
            "NamiPluginV1WithAntiSniperDiamond",
        ),
        (
            "0x3a4ed61b122ee7a33bb754fa71095ad92a857f71",
            "NamiPluginV1WithAntiSniperExtension",
        ),
        (
            "0x146669e5670c08730599ed8182ac979c5d04e5d2",
            "NyseFeeSource",
        ),
    ] {
        let s = &d["sources"][a];
        assert_eq!(
            (s["name"].as_str(), s["runtimeMatch"].as_str()),
            (Some(name), Some("match")),
            "{a}"
        );
    }
}

/// Порт _swapFee: подмена с истечением и затуханием, пределы и смешение сегментов — по формулам исходника.
#[test]
fn nami_swap_fee_port_follows_source_branches() {
    let mut p = Params {
        base_fee: 500,
        source_enabled: true,
        floor: 300,
        cap: 50000,
        premium: [100, 0],
        decay_window: 1000,
        fee_override: [2000, 0],
        expires_at: 10_000,
        max_discount_bps: 0,
        segment_fees: [0; 16],
    };
    p.segment_fees[2] = 500;
    p.segment_fees[5] = 700;
    // SESSION → CLOSE_RAMP на половине: 500 + (700 − 500) · 5000 / 10000 = 600; сторона 0→1 + премия 100.
    assert_eq!(swap_fee(&p, Some((2, 5, 5000)), 0, false), Some(600));
    // Подмена 0→1 до истечения — 2000; после — затухание к 700 за decayWindow; после окна — сама сторона.
    assert_eq!(swap_fee(&p, Some((2, 5, 5000)), 9_999, true), Some(2000));
    assert_eq!(
        swap_fee(&p, Some((2, 5, 5000)), 10_500, true),
        Some(1350) // 700 + (2000 − 700) · 500 / 1000
    );
    assert_eq!(swap_fee(&p, Some((2, 5, 5000)), 11_000, true), Some(700));
    // Сегмент без своей комиссии и id вне 16 — базовая; пределы floor.
    assert_eq!(swap_fee(&p, Some((0, 0, 0)), 20_000, false), Some(500));
    assert_eq!(swap_fee(&p, Some((16, 16, 0)), 20_000, false), Some(500));
    p.floor = 900;
    assert_eq!(swap_fee(&p, Some((0, 0, 0)), 20_000, false), Some(900));
    // Источник включён, сегмента нет — комиссии нет; cap = 0 — только база сегмента.
    assert_eq!(swap_fee(&p, None, 0, false), None);
    p.cap = 0;
    assert_eq!(swap_fee(&p, Some((5, 5, 0)), 0, true), Some(700));
}

/// Treble Spot (блок 63577222, режим treble того же скрипта): 22 пула из справочника бота — плагин
/// AlgebraLimitOrderPlugin, записанный в реестре (прежняя проверка treble_spot.rs); USDC/TIBBIR — AlgebraBasePluginV1
/// Integral 1.2 вне реестра: нормализованный код равен dex.plugin_direct_hashes профиля, флаги 195, immutable
/// фабрики — AlgebraFactory Treble; адаптивная кривая 1.2 — комиссия по ответу beforeSwap не определяется (отказ).
#[test]
fn treble_spot_plugin_outside_registry_takes_the_shared_direct_form() {
    let raw = include_bytes!("data/base_algebra_treble_forms_2026-11-28.json.gz");
    let d: Value = serde_json::from_reader(flate2::read::GzDecoder::new(&raw[..])).unwrap();
    let p = profile("treble-spot");
    assert_eq!(
        (
            d["chain_id"].as_u64(),
            d["block_hash"] == d["block_hash_after"]
        ),
        (Some(8453), true)
    );
    let expected: B256 = p["dex.plugin_direct_hashes"][0]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let (mut registered, mut direct) = (0, 0);
    for r in d["treble"].as_array().unwrap() {
        let pool: Address = r["pool"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            (&r["factory"], &r["factory.poolByPair"]),
            (&p["dex.factory"], &r["pool"])
        );
        assert_eq!(r["pool.fee"], r["plugin.getCurrentFee"], "{pool}");
        if r["registry.pluginByPool"] == r["plugin"] {
            assert_eq!(r["source"][0], "AlgebraLimitOrderPlugin");
            assert_eq!(r["globalState"][3], 215);
            registered += 1;
            continue;
        }
        let code: Bytes = r["plugin.code"].as_str().unwrap().parse().unwrap();
        assert_eq!(template(&code, pool), Some(expected), "{pool}");
        assert_eq!(r["registry.pluginByPool"], format!("{:#x}", Address::ZERO));
        assert_eq!(
            (r["source"][0].as_str(), r["source"][1].as_str()),
            (Some("AlgebraBasePluginV1"), Some("match"))
        );
        let immutable = r["source"][2]["2439"].as_str().unwrap();
        assert_eq!(p["dex.factory"], format!("0x{}", &immutable[26..]));
        assert_eq!(r["plugin.pool"], r["pool"]);
        assert_eq!(u(&r["globalState"][3]) & 0x81, 0x81);
        // Integral 1.2: beforeSwap возвращает overrideFee = 0 и ставит комиссию через setFee — форма принимается
        // только с плоской кривой. У USDC/TIBBIR кривая адаптивная (alpha 5000 / 10000) — комиссию eth_call не даёт,
        // пул отклоняется с причиной (точная комиссия — eth_simulateV1, docs/TASKS.md).
        let (before, cfg) = (&r["plugin.beforeSwap"], &r["plugin.feeConfig"]);
        assert_eq!(
            (before[0].as_str(), before[1].as_u64()),
            (Some("0x029c1cb7"), Some(0))
        );
        let fee = direct_fee(
            0,
            u(&before[2]) as u32,
            (u(&cfg[0]) as u16, u(&cfg[1]) as u16, u(&cfg[6]) as u16),
        );
        assert_eq!((fee, u(&cfg[0]), u(&cfg[1])), (None, 5000, 10000), "{pool}");
        direct += 1;
    }
    assert_eq!((registered, direct), (22, 1));
}

/// Комиссия формы без реестра по ответу beforeSwap: overrideFee (1.2.2), baseFee плоской кривой при overrideFee = 0
/// (1.2), отказ при адаптивной кривой 1.2 и при pluginFee ≠ 0.
#[test]
fn direct_plugin_fee_follows_before_swap_answer() {
    assert_eq!(direct_fee(3182, 0, (3000, 12000, 250)), Some(3182));
    assert_eq!(direct_fee(0, 0, (0, 0, 3000)), Some(3000));
    assert_eq!(direct_fee(0, 0, (2900, 0, 100)), None);
    assert_eq!(direct_fee(3182, 1, (0, 0, 3000)), None);
    assert_eq!(direct_fee(70_000, 0, (0, 0, 3000)), None);
}
