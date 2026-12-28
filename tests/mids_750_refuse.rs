//! Файл: tests/mids_750_refuse.rs
//! Что проверяет: решение 750 — отказы сборки доли через промежуточную остались, и у каждого своя причина при любом порядке списка
//! промежуточных (раньше перевёрнутая запись пары отвечала одним «пулы доли не образуют путь…» на всё): разрыв пути, неверный
//! выход, выключенная и налоговая промежуточная, сторона с отказом квотера, неизмеренный налог, устаревшая запись, нехватка
//! ликвидности, прямой режим через два роутера, минимум выше ожидаемого.
//! Данные — запись случая SPCXB (tests/mids_750_common). Кто вызывает: cargo test.

mod mids_750_common;
mod route_common;

use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{CheckState, RouteHop, Side, TokenTaxes};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::live;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::quote::via::Via;
use mids_750_common::deal::{built, cell};
use mids_750_common::{BACK, MARS, PAIR, PCS, SPCXB, UNI, USDT, check, scene, zero};

/// Причина отказа сборки сделки записи после `spoil`.
async fn refusal(name: &str, spcxb_first: bool, spoil: impl FnOnce(&Parts, &mut Value)) -> String {
    let (p, mut c) = (scene(spcxb_first).await, cell(name));
    spoil(&p, &mut c);
    let err = built(&p, &c).await.map(|_| ()).expect_err("сборка обязана отказать");
    err.message
}

fn hex(r: &arb::core::types::PoolRef) -> String {
    format!("{:#x}", r.address())
}

#[tokio::test]
async fn every_refusal_keeps_its_own_reason_in_any_order() {
    const PATH: &str = "пулы доли не образуют путь через промежуточную монету";
    for first in [true, false] {
        for name in ["покупка, одна доля", "продажа, одна доля"] {
            let buy = name.starts_with("покупка");
            let has = |got: String, want: &str| assert!(got.contains(want), "{name}, SPCXB первым = {first}: «{got}», ждали «{want}»");
            // Разрыв: два пула MARSCOIN — USDT; неверный выход: путь ведёт в другую монету; порядок пулов обратный.
            has(refusal(name, first, |_, c| c["legs"][0]["pools"] = json!([hex(&PCS), hex(&UNI)])).await, PATH);
            has(refusal(name, first, |_, c| c["legs"][0]["pools"] = json!([hex(&BACK), hex(&PAIR)])).await, PATH);
            has(refusal(name, first, |_, c| c["legs"][0]["pools"].as_array_mut().unwrap().reverse()).await, PATH);
            // Промежуточная: выключена, не проверена, с налогом.
            let off = |p: &Parts, _: &mut Value| p.mids.set(vec![Mid { address: SPCXB, ticker: "SPCXB".into() }]);
            has(refusal(name, first, off).await, "сейчас не включена");
            has(refusal(name, first, |p, _| check(p, "MARSCOIN", MARS, CheckState::NotChecked)).await, "налоги промежуточной монеты не проверены");
            let taxed = CheckState::Known(TokenTaxes { transfer_pct: Decimal::ONE, ..zero() });
            has(refusal(name, first, |p, _| check(p, "MARSCOIN", MARS, taxed)).await, "у промежуточной монеты налог");
            // Пара: квотер отказал на стороне шага (другая сторона цела), налог шага не измерен, запись недостоверна.
            // SPCXB первым — монета записи пары MARSCOIN: покупка SPCXB идёт её стороной «продажа».
            let side = if first == buy { Side::Sell } else { Side::Buy };
            has(refusal(name, first, |p, _| p.checks.update_pool(&PAIR, |f| match side {
                Side::Buy => f.quoter.buy = Some(Err("квотер отказал".into())),
                Side::Sell => f.quoter.sell = Some(Err("квотер отказал".into())),
            })).await, "квотер отказал");
            has(refusal(name, first, |p, _| p.checks.update_pool(&PAIR, |f| f.taxes = None)).await, "не измерен пробным обменом");
            has(refusal(name, first, |p, _| { p.registry.update(&PAIR, |e| e.valid = false); }).await, "недостоверны");
            // Объём больше ликвидности: покупка просит у пары больше, чем в ней есть; продажа — больше, чем примет карта тиков.
            let much = |_: &Parts, c: &mut Value| {
                let n = json!(format!("4000{}", "0".repeat(if buy { 18 } else { 24 })));
                c["legs"][0]["amount_in"] = n.clone();
                c["legs"][0]["expected"][1] = n;
            };
            has(refusal(name, first, much).await, if buy { "расчёт обмена невозможен" } else { "не исполним целиком" });
        }
    }
}

/// Прямой режим не собирает путь через два роутера: пул Uniswap V3 и пара PancakeSwap V2.
#[tokio::test]
async fn the_direct_mode_refuses_two_routers() {
    for first in [true, false] {
        let p = scene(first).await;
        // Роутер Uniswap в BSC (config площадки) — не роутер PancakeSwap.
        let ur = json!("0x1906c1d672b88cd1b9ac7593301ca990f94eae07");
        p.ctx.settings.set("dex.universal_router", Scope::Dex("uniswap_v3".into()), Some(ur), "тест").await.unwrap();
        let hops: Vec<RouteHop> = [UNI, PAIR].iter().map(|r| {
            let e = p.registry.get(r).unwrap();
            RouteHop { family: e.family.id.into(), kind: e.pool.kind, pool: r.clone(), fee_mode: None }
        }).collect();
        let (q, taxes) = (p.quoting(), zero());
        let v = Via { q: &q, coin: SPCXB, usdt: USDT, side: Side::Buy, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
        let err = live::path(&v, &hops, Decimal::ONE, true).await.map(|_| ()).expect_err("два роутера");
        assert!(err.message.contains("Universal Router"), "SPCXB первым = {first}: {}", err.message);
        live::path(&v, &hops, Decimal::ONE, false).await.unwrap_or_else(|e| panic!("SPCXB первым = {first}: {}", e.message));
    }
}
