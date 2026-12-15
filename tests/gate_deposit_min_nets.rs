//! Файл: tests/gate_deposit_min_nets.rs
//! Что делает: решение 535 — минимум депозита Gate по сети монеты (не только venue.bsc_network) на реально
//! записанных ответах Gate:
//! - справочник монет 04.11 (tests/data/cex_samples_2026_11_04/gate_spot_currencies.json, GET /spot/currencies):
//!   у монет только с сетью BASEEVM (без BSC) прежний план круга (одна сеть BSC) минимум не спрашивал — монета
//!   уходила в «сети BSC нет»; новый план (plan_by) спрашивает её адрес депозита в её сети BASEEVM; монеты BSC —
//!   тот же план, что раньше (байт в байт по составу, порядку и счётчикам);
//! - выбор сети запроса по требованию ядра (pick_net): BSC первой, как раньше; закрыт/нет BSC — своя сеть монеты.
//!
//! Минимум на валюту (один на все сети) — tests/gate_deposit_min_currency.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: venues/gate (deposit_plan, networks_parse), core/types. Моков нет.

use std::collections::HashMap;

use serde_json::Value;

use arb::core::types::{Asset, ChainId, CoinNetworkInfo, VenueId};
use arb::venues::gate::deposit_plan::{pick_net, plan, plan_by};
use arb::venues::gate::networks_parse;

const DIR: &str = "tests/data/cex_samples_2026_11_04";
/// Имена сетей Gate — как в записях (BSC — «BSC», Base — «BASEEVM», tests/base_circle_gate_2026_11_29.rs).
const BSC: &str = "BSC";
const BASE: &str = "BASEEVM";

fn currencies() -> Value {
    let raw = std::fs::read_to_string(format!("{DIR}/gate_spot_currencies.json")).expect("запись");
    serde_json::from_str(&raw).expect("JSON")
}

/// Справочник сетей формата ядра по записи (все сети монет; адрес контракта — у сети BSC).
fn networks() -> Vec<CoinNetworkInfo> {
    networks_parse::parse_networks(
        &currencies(),
        &Value::Array(vec![]),
        BSC,
        &VenueId("gate".into()),
        false,
        &HashMap::new(),
        &|_| Some(2),
    )
    .expect("разбор")
    .list
}

/// Монеты подписки сети BSC (старая база — без сети, core/subscribe.rs wanted) и сети Base (сеть «base»).
fn subscription(list: &[CoinNetworkInfo]) -> (Vec<Asset>, Vec<Asset>) {
    let bsc = list
        .iter()
        .filter(|n| n.network == BSC && n.asset.contract.is_some())
        .map(|n| n.asset.clone())
        .collect();
    let base = list
        .iter()
        .filter(|n| n.network == BASE)
        .map(|n| Asset {
            chain: Some(ChainId("base".into())),
            ticker: n.asset.ticker.clone(),
            contract: None,
        })
        .collect();
    (bsc, base)
}

/// Имя сети Gate монеты — как deposit_round.rs net_of в старой базе: без сети — BSC, «base» — BASEEVM.
fn legacy_net(a: &Asset) -> Option<String> {
    match a.chain.as_ref().map(|c| c.0.as_str()) {
        None => Some(BSC.into()),
        Some("base") => Some(BASE.into()),
        Some(_) => None,
    }
}

/// Ввод монеты в сети по справочнику — как Networks::deposit_open (нет записи — закрыт).
fn open_in<'a>(list: &'a [CoinNetworkInfo], ticker: &'a str) -> impl Fn(&str) -> Option<bool> + 'a {
    move |net: &str| {
        let rec = list
            .iter()
            .find(|n| n.asset.ticker == ticker && n.network == net);
        Some(rec.is_some_and(|n| n.deposit_enabled))
    }
}

#[test]
fn bsc_plan_unchanged() {
    let list = networks();
    let (bsc, _) = subscription(&list);
    let old = plan(&bsc, Some(list.as_slice()), BSC, &|_: &str| false, None);
    let new = plan_by(
        &bsc,
        Some(list.as_slice()),
        &legacy_net,
        &|_: &str| false,
        None,
    );
    let t = |p: &[Asset]| p.iter().map(|a| a.ticker.clone()).collect::<Vec<_>>();
    assert_eq!(t(&old.ask), t(&new.ask));
    assert_eq!(
        (old.closed, old.no_bsc, old.no_name),
        (new.closed, new.no_bsc, 0)
    );
    assert!(new.nets.iter().all(|n| n == BSC));
    assert_eq!(new.nets.len(), new.ask.len());
}

#[test]
fn base_coins_asked_in_their_network() {
    let list = networks();
    let (bsc, base) = subscription(&list);
    // Ожидание — прямо из записи: монеты с сетью BASEEVM, ввод в BASEEVM открыт и монета не снята.
    let mut base_open = 0;
    let mut base_no_bsc_open = vec![];
    for c in currencies().as_array().expect("массив") {
        let delisted = c["delisted"] == Value::Bool(true);
        let chains: Vec<&Value> = c["chains"].as_array().into_iter().flatten().collect();
        let has_bsc = chains.iter().any(|ch| ch["name"] == BSC);
        for ch in &chains {
            if ch["name"] == BASE && !delisted && ch["deposit_disabled"] != Value::Bool(true) {
                base_open += 1;
                if !has_bsc {
                    base_no_bsc_open.push(c["currency"].as_str().expect("currency").to_string());
                }
            }
        }
    }
    assert!(
        base_no_bsc_open.contains(&"B3".to_string()),
        "в записи B3 — только BASEEVM, ввод открыт"
    );
    // Было (одна сеть BSC на все монеты): монеты Base без сети BSC не спрашиваются никогда.
    let old = plan(&base, Some(list.as_slice()), BSC, &|_: &str| false, None);
    assert!(
        old.ask
            .iter()
            .all(|a| !base_no_bsc_open.contains(&a.ticker))
    );
    // Стало: каждая монета — в своей сети.
    let all: Vec<Asset> = bsc.iter().chain(&base).cloned().collect();
    let p = plan_by(
        &all,
        Some(list.as_slice()),
        &legacy_net,
        &|_: &str| false,
        None,
    );
    let asked_base: Vec<&Asset> = p.ask.iter().filter(|a| a.chain.is_some()).collect();
    assert_eq!(asked_base.len(), base_open);
    for t in &base_no_bsc_open {
        let i = p
            .ask
            .iter()
            .position(|a| &a.ticker == t && a.chain.is_some())
            .expect("спрошена");
        assert_eq!(p.nets[i], BASE);
    }
    // Новая база «только Base»: монета без сети имени сети не получает (не молчаливое BSC).
    let new_base = |a: &Asset| a.chain.as_ref().and(legacy_net(a));
    let only = plan_by(
        &all,
        Some(list.as_slice()),
        &new_base,
        &|_: &str| false,
        None,
    );
    assert_eq!(only.no_name, bsc.len());
    assert_eq!(only.ask.len(), base_open);
}

#[test]
fn core_request_network_choice() {
    let list = networks();
    let both: Vec<String> = vec![BSC.into(), BASE.into()];
    // Ввод в BSC открыт — сеть BSC, как раньше.
    assert_eq!(
        pick_net(false, &both, &open_in(&list, "CAKE"), false),
        Some(BSC)
    );
    // Только BASEEVM (B3): раньше (одна сеть BSC) — запроса нет; теперь — сеть монеты.
    let b3 = open_in(&list, "B3");
    assert_eq!(pick_net(false, &[BSC.to_string()], &b3, false), None);
    assert_eq!(pick_net(false, &both, &b3, false), Some(BASE));
    assert_eq!(pick_net(false, &[BASE.to_string()], &b3, false), Some(BASE));
    // Минимум известен, отказ при этом справочнике, пустое имя BSC (подсказка имён) — запроса нет.
    assert_eq!(pick_net(true, &both, &b3, false), None);
    assert_eq!(pick_net(false, &both, &b3, true), None);
    assert_eq!(
        pick_net(false, &[String::new(), BASE.into()], &b3, false),
        None
    );
    // Справочника ещё нет — первая своя сеть (BSC), как раньше.
    assert_eq!(pick_net(false, &both, &|_: &str| None, false), Some(BSC));
}
