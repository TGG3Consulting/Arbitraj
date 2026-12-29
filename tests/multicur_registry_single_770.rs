//! Файл: tests/multicur_registry_single_770.rs
//! Что проверяет: решение 770, П3.1 (К9, К18) — при одной валюте у бирж справочник монет, его JSON, порядок и число направлений те же,
//! что у сборки до пакета. Снимок tests/data/multicur_770/registry_single.txt снят этим же тестом на коммите 4bb1eda20 (справочник до П3.1).
//! Второй снимок (registry_live.txt, критик П3.1, М2) — пересборка живого ядра там же: площадка DEX с пулами, налоги, чёрный список,
//! нативная монета и токен её обёртки.
//! Входы — tests/multicur_registry_common: записанные сети BingX и Gate, состояния пар, пулы и налоги составлены.
//! Кто вызывает: cargo test. От чего зависит: arb::core::registry_build.
mod multicur_registry_common;

use std::collections::{BTreeMap, HashMap};
use alloy_primitives::{Address, keccak256};
use arb::core::registry::{CoinEntry, Inputs};
use arb::core::registry_build::{Part, build_part};
use arb::core::subscribe::dex_tradable;
use arb::core::types::Pool;
use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use multicur_registry_common::{live, market, networks, pool_event, taxes_event, tickers, token, usdt, v};
use serde_json::{Value, json};

fn hash(x: &impl serde::Serialize) -> String {
    format!("{:#x}", keccak256(serde_json::to_vec(x).unwrap()))
}

/// Сколько присутствий с каждой причиной и сколько без причин.
fn reasons(list: &[CoinEntry]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for p in list.iter().flat_map(|c| &c.presence) {
        let name = p.excluded.first().map_or("нет причин".into(), |e| format!("{e:?}"));
        *out.entry(name.split('(').next().unwrap().to_string()).or_default() += 1;
    }
    out
}

#[test]
#[allow(clippy::useless_conversion)]
fn registry_of_one_currency_is_the_same() {
    let nets = networks();
    let m = market(&nets);
    let kinds = vec![(v("bingx"), VenueKind::Cex), (v("gate"), VenueKind::Cex), (v("bsc_dex"), VenueKind::Dex)];
    let quote = HashMap::from([(v("bingx"), "USDT".to_string().into()), (v("gate"), "USDT".to_string().into())]);
    let bsc = HashMap::from([(v("bingx"), "BEP20".to_string()), (v("gate"), "BSC".to_string())]);
    let mut out = String::new();
    for (name, gate) in [("свежий", Ok(())), ("устарел", Err("устарел".to_string()))] {
        let fresh = HashMap::from([(v("bingx"), Ok(())), (v("gate"), gate)]);
        for part in [Part::Live, Part::Inert] {
            let list = build_part(
                &Inputs {
                    venues: &kinds,
                    networks: &nets,
                    usdt: None,
                    quote: &quote,
                    bsc_network: &bsc,
                    pairs_fresh: &fresh,
                    market: &m,
                    pool_ok: &|_: &Pool| Ok(()),
                    intermediate: &HashMap::new(),
                    native: None,
                },
                part,
            );
            let dirs: Vec<_> = list.iter().flat_map(|c| c.directions()).collect();
            let dex: Vec<&str> = list.iter().filter(|c| dex_tradable(c, &kinds, &m)).map(|c| c.asset.ticker.as_str()).collect();
            out += &format!("== {name}, {part:?}: монет {}, {}\n", list.len(), hash(&list));
            out += &format!("причины: {:?}\n", reasons(&list));
            out += &format!("направлений {}, {}\n", dirs.len(), hash(&dirs));
            out += &format!("подписка DEX {}, {}\n", dex.len(), hash(&dex));
            for d in dirs.iter().take(12) {
                out += &format!("{} {} → {}\n", d.asset.ticker, d.buy_on.0, d.sell_on.0);
            }
        }
    }
    let want = std::fs::read_to_string("tests/data/multicur_770/registry_single.txt").unwrap_or_default();
    assert!(out == want, "справочник одной валюты изменился:\n<<<\n{out}>>>");
}

/// Обёртка нативной монеты BSC.
const WBNB: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";

/// Монеты справочника без времени входа в чёрный список.
fn timeless(list: &[CoinEntry]) -> Vec<Value> {
    let mut all: Vec<Value> = list.iter().map(|c| serde_json::to_value(c).unwrap()).collect();
    for c in &mut all {
        if let Some(b) = c["block"].as_object_mut() {
            b.remove("since");
        }
    }
    all
}

#[tokio::test]
async fn rebuild_of_one_currency_is_the_same() {
    let core = live::core("single").await;
    let set = async |name: &'static str, scope: Scope, x: Value| {
        core.inner.deps.settings.set(name, scope, Some(x), "тест").await.unwrap();
    };
    let on = |id: &str| Scope::Venue(id.into());
    for id in ["bingx", "gate"] {
        set("venue.symbols_stale_s", on(id), json!(100_000_000)).await;
    }
    set("venue.quote_asset", on("bsc_dex"), json!("USDT")).await;
    set("venue.enabled", on("bsc_dex"), json!(true)).await;
    set("dex.native_ticker", on("bsc_dex"), json!("BNB")).await;
    set("dex.native_wrapped", on("bsc_dex"), json!(WBNB)).await;
    for name in ["tax.max_buy_pct", "tax.max_sell_pct", "tax.max_transfer_pct"] {
        set(name, Scope::Global, json!("1")).await;
    }
    set("coin.blocked", Scope::Coin("RWA".into()), json!(true)).await;
    // Нативная BNB у bingx — с адресом обёртки, как её ставит ядро; у gate под этим адресом — токен WBNB.
    let wrapped: Address = WBNB.parse().unwrap();
    let mut nets = networks();
    for (id, name) in [("bingx", "BNB"), ("gate", "WBNB")] {
        let mut list = nets[&v(id)].to_vec();
        let i = list.iter().position(|i| i.asset.ticker == "BNB" && ["BSC", "BEP20"].contains(&i.network.as_str())).unwrap();
        (list[i].asset.ticker, list[i].asset.contract) = (name.into(), Some(wrapped));
        nets.insert(v(id), std::sync::Arc::new(list));
    }
    let mut m = market(&nets);
    let cash = usdt(&nets);
    for (i, t) in tickers(&nets, "bingx").iter().enumerate() {
        let Some(a) = token(&nets, "bingx", t).filter(|a| i % 3 != 0 && *a != cash) else { continue };
        m.apply(pool_event(a, cash));
        match i % 5 {
            0 => {}
            1 => drop(m.apply(taxes_event(t, a, None))),
            2 => drop(m.apply(taxes_event(t, a, Some(7)))),
            _ => drop(m.apply(taxes_event(t, a, Some(0)))),
        }
    }
    let mut kinds = live::kinds();
    kinds.push((v("bsc_dex"), VenueKind::Dex));
    *core.inner.kinds.write().unwrap() = kinds.clone();
    *core.inner.networks.write().unwrap() = nets;
    *core.inner.market.write().unwrap() = m;
    for _ in 0..2 {
        arb::core::rebuild::rebuild(&core).await;
    }
    let book = core.inner.coins.read().unwrap().clone();
    let dirs: Vec<_> = book.live.iter().flat_map(|c| c.directions()).collect();
    let blocks = |f: fn(&CoinEntry) -> bool| book.live.iter().filter(|c| f(c)).count();
    let native = book.live.iter().find(|c| c.asset.contract == Some(wrapped)).map(|c| timeless(std::slice::from_ref(c)));
    let mut out = format!("рабочих {}, {}\n", book.live.len(), hash(&timeless(&book.live)));
    out += &format!("неподвижных {}, {}\n", book.inert.len(), hash(&timeless(&book.inert)));
    out += &format!("причины: {:?}\n", reasons(&book.live));
    out += &format!("в чёрном списке {}, не оценить {}\n", blocks(|c| c.block.is_some()), blocks(|c| c.problem.is_some()));
    out += &format!("нативная {}\n", serde_json::to_string(&native).unwrap());
    out += &format!("USDT {:?}\n", core.inner.usdt.read().unwrap());
    out += &format!("направлений {}, {}\n", dirs.len(), hash(&dirs));
    for d in dirs.iter().take(40) {
        out += &format!("{} {} → {}\n", d.asset.ticker, d.buy_on.0, d.sell_on.0);
    }
    let want = std::fs::read_to_string("tests/data/multicur_770/registry_live.txt").unwrap_or_default();
    assert!(out == want, "справочник живого ядра при одной валюте изменился:\n<<<\n{out}>>>");
}
