//! Файл: tests/t533_common/mod.rs
//! Что делает: решение 533 — общие помощники тестов «биржа ↔ биржа по сети своего бота»: ядро t198_common (SQLite во
//! временной папке; новая база — метка storage/base_mark.rs) с биржами bingx и mexc (валюта и имена своих сетей — по
//! тесту) и площадками DEX теста (dex.chain, dex.net_currency); справочники сетей бирж из записанных ответов 2026-11-21
//! (tests/data/bingx_2026-11-21, tests/data/mexc_2026-11-21, config_getall.json) — разбор адаптеров по своим сетям из
//! настроек, привязка к сети ядром (net_chain::prepare), адрес валюты сети — registry_build::usdt_address_in.
//! Кто вызывает: tests/cex_net_533.rs, tests/cex_net_533_refuse.rs.
//! От чего зависит: arb::core (net_chain, registry_build), arb::gateway::own_nets, arb::venues::{bingx, mexc},
//! t198_common. Моков нет.

#![allow(dead_code)]

#[path = "../t198_common/mod.rs"]
mod t198_common;

use std::collections::HashMap;
use std::sync::Arc;

use alloy_primitives::{Address, address};
use serde_json::{Value, json};

use arb::core::Core;
use arb::core::types::{Asset, ChainId, Direction, VenueId};
use arb::gateway::contract::VenueKind;
use arb::gateway::own_nets;
use arb::settings::read::At;
use arb::settings::scope::Scope;

/// USDT BEP20 и USDC BASE — адреса из записанных ответов (config_getall.json обеих бирж).
pub const USDT_BSC: Address = address!("0x55d398326f99059ff775485246999027b3197955");
pub const USDC_BASE: Address = address!("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");

/// Площадка по id. Ошибок нет.
pub fn v(id: &str) -> VenueId {
    VenueId(id.into())
}

/// Сеть Base ядра (dex.chain площадки base_dex). Ошибок нет.
pub fn base() -> ChainId {
    ChainId("base".into())
}

/// Задаёт настройку. Паника — запись не прошла.
pub async fn set(core: &Core, name: &str, scope: Scope, val: Value) {
    let s = &core.inner.deps.settings;
    s.set(name, scope, Some(val), "тест").await.unwrap();
}

/// Ядро: биржи bingx и mexc (валюта `cash`, имена сетей `nets` — настройка → [bingx, mexc]) и площадки DEX `dex`
/// (id, dex.chain, валюта сети), все включены. Новая база — метка до чтения настроек.
pub async fn core(
    name: &str,
    new_base: bool,
    cash: &str,
    nets: &[(&str, [&str; 2])],
    dex: &[(&str, &str, &str)],
) -> Core {
    let core = t198_common::start(name).await;
    if new_base {
        core.inner.deps.db.mark_new_base().unwrap();
    }
    let mut kinds = vec![(v("bingx"), VenueKind::Cex), (v("mexc"), VenueKind::Cex)];
    for (id, chain, cur) in dex {
        kinds.push((v(id), VenueKind::Dex));
        let sc = Scope::Venue((*id).into());
        set(&core, "venue.enabled", sc.clone(), json!(true)).await;
        set(&core, "dex.chain", sc.clone(), json!(chain)).await;
        set(&core, "dex.net_currency", sc, json!(cur)).await;
    }
    *core.inner.kinds.write().unwrap() = kinds;
    for (i, id) in ["bingx", "mexc"].into_iter().enumerate() {
        let sc = Scope::Venue(id.into());
        set(&core, "venue.enabled", sc.clone(), json!(true)).await;
        set(&core, "venue.quote_asset", sc.clone(), json!(cash)).await;
        for (key, names) in nets {
            set(&core, key, sc.clone(), json!(names[i])).await;
        }
    }
    core
}

/// Записанный ответ биржи. Паника — файла нет.
pub fn read(dir: &str) -> Value {
    let raw = std::fs::read_to_string(format!("tests/data/{dir}/config_getall.json")).unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// Справочники сетей обеих бирж: разбор адаптера по своим сетям из настроек → ядро (net_chain::prepare, как
/// registry_sync.rs) → Inner.networks; адрес валюты сети `tag` — тем же кодом, что rebuild.rs. Паника — разбор не прошёл.
pub fn feed(core: &Core, cash: &str, tag: Option<&ChainId>) -> Address {
    let s = &core.inner.deps.settings;
    let at = |id| At {
        venue: Some(id),
        coin: None,
    };
    let bx = own_nets::read(s, at("bingx")).unwrap();
    let bx = arb::venues::bingx::wallet::parse_networks(
        &read("bingx_2026-11-21")["data"],
        bx,
        &v("bingx"),
    );
    let mx = own_nets::read(s, at("mexc")).unwrap();
    let sym = arb::venues::mexc::symbols::Symbols::default();
    let mx = arb::venues::mexc::networks_parse::parse_networks(
        &read("mexc_2026-11-21"),
        mx,
        &v("mexc"),
        false,
        &sym,
    );
    let mut nets = HashMap::new();
    nets.insert(
        v("bingx"),
        Arc::new(arb::core::net_chain::prepare(
            core,
            &v("bingx"),
            bx.unwrap(),
        )),
    );
    nets.insert(
        v("mexc"),
        Arc::new(arb::core::net_chain::prepare(
            core,
            &v("mexc"),
            mx.unwrap().list,
        )),
    );
    let quote: HashMap<VenueId, arb::core::quotes::Quotes> =
        [(v("bingx"), cash.to_string().into()), (v("mexc"), cash.to_string().into())].into();
    let addr = arb::core::registry_build::usdt_address_in(&nets, &quote, tag, cash).unwrap();
    *core.inner.networks.write().unwrap() = nets;
    match tag {
        None => *core.inner.usdt.write().unwrap() = Ok(addr),
        Some(c) => {
            let mut other = core.inner.usdt_other.write().unwrap();
            other.insert(c.clone(), addr);
        }
    }
    addr
}

/// Направление биржа ↔ биржа: покупка на mexc, продажа на bingx; выручка возвращается bingx → mexc.
pub fn dir(chain: Option<ChainId>) -> Direction {
    let asset = Asset {
        chain,
        ticker: "SKATE".into(),
        contract: Some(USDT_BSC),
    };
    Direction {
        asset,
        buy_on: v("mexc"),
        sell_on: v("bingx"),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}
