//! Файл: tests/multicur_registry_single_770.rs
//! Что проверяет: решение 770, П3.1 (К9, К18) — при одной валюте у бирж справочник монет, его JSON, порядок и число направлений те же,
//! что у сборки до пакета. Снимок tests/data/multicur_770/registry_single.txt снят этим же тестом на коммите 4bb1eda20 (справочник до П3.1).
//! Входы — tests/multicur_registry_common: записанные сети BingX и Gate, состояния пар составлены.
//! Кто вызывает: cargo test. От чего зависит: arb::core::registry_build.
mod multicur_registry_common;

use std::collections::{BTreeMap, HashMap};

use alloy_primitives::keccak256;
use arb::core::registry::{CoinEntry, Inputs};
use arb::core::registry_build::{Part, build_part};
use arb::core::subscribe::dex_tradable;
use arb::core::types::Pool;
use arb::gateway::contract::VenueKind;
use multicur_registry_common::{market, networks, v};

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
