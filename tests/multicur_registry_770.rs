//! Файл: tests/multicur_registry_770.rs
//! Что проверяет: решение 770, П3.1 — справочник монет с парами к нескольким валютам биржи:
//! - направление — на каждое сочетание годных пар обеих сторон; монета без пары к основной валюте торгуется (К2, Б4);
//! - валюты списка, основная и валюта сети — деньги, а не монеты; прочие тикеры — монеты, как раньше;
//! - причина — у каждой пары своя: нет пары, закрыта, не хватило канала (SpotPairs.cut), валюту убрали из списка;
//! - третья валюта — тикер ZUSD, которого в коде нет (К4); смена списка пересобирает справочник; CoinEx второй пары не получает;
//! - временный замок исполнителя: вторая валюта посчитана, но сделки нет.
//!
//! Сети монет — записанные (BingX, Gate), пары и стаканы составлены: tests/multicur_registry_common.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{multicur_registry_common, usdt_return_common, size_common}.
mod multicur_registry_common;
mod size_common;
mod usdt_return_common;

use std::collections::HashMap;
use std::time::Duration;

use arb::core::Core;
use arb::core::executor::{Start, accepted};
use arb::core::market_state::MarketState;
use arb::core::quotes::{Quotes, is_money, known};
use arb::core::registry::{CoinEntry, Exclusion, Inputs, Presence, build};
use arb::core::start_reason::not_tradable;
use arb::core::subscribe::dex_tradable;
use arb::core::types::{Asset, Cash, Pool};
use arb::core::{registry_chains, venue_ticker};
use arb::gateway::contract::VenueKind;
use arb::gateway::events::SpotPairState;
use arb::settings::scope::Scope;
use multicur_registry_common::{book_event, networks, pair, pairs_event, pairs_event_at, v};
use serde_json::{Value, json};
use usdt_return_common::{dir, start_with};

/// Монета записи с одним адресом у обеих бирж.
const COIN: &str = "RWA";

fn named(t: &str) -> Cash {
    Cash::Named(t.into())
}

/// Валюты биржи со списком: основная — USDT.
fn quotes(list: &[&str]) -> Quotes {
    let label = |t: &&str| (if *t == "USDT" { Cash::Base } else { named(t) }, t.to_string());
    let mut money: Vec<String> = list.iter().map(|t| t.to_string()).collect();
    if !list.contains(&"USDT") {
        money.push("USDT".into());
    }
    Quotes { main: "USDT".into(), list: list.iter().map(label).collect(), money }
}

fn kinds() -> Vec<(arb::core::types::VenueId, VenueKind)> {
    vec![(v("bingx"), VenueKind::Cex), (v("gate"), VenueKind::Cex)]
}

/// Рынок: у каждой биржи — эти пары, и на каждую — стакан.
fn market(bingx: Vec<SpotPairState>, gate: Vec<SpotPairState>) -> MarketState {
    let mut m = MarketState::default();
    for (venue, pairs) in [("bingx", bingx), ("gate", gate)] {
        for p in &pairs {
            m.apply(book_event(venue, &p.ticker, p.cash.clone()));
        }
        m.apply(pairs_event(venue, pairs, vec![]));
    }
    m
}

fn registry(m: &MarketState, bingx: Quotes, gate: Quotes) -> Vec<CoinEntry> {
    let bsc = HashMap::from([(v("bingx"), "BEP20".to_string()), (v("gate"), "BSC".to_string())]);
    let fresh = HashMap::from([(v("bingx"), Ok(())), (v("gate"), Ok(()))]);
    build(&Inputs {
        venues: &kinds(),
        networks: &networks(),
        usdt: None,
        quote: &HashMap::from([(v("bingx"), bingx), (v("gate"), gate)]),
        bsc_network: &bsc,
        pairs_fresh: &fresh,
        market: m,
        pool_ok: &|_: &Pool| Ok(()),
        intermediate: &HashMap::new(),
        native: None,
    })
}

fn coin(list: &[CoinEntry]) -> CoinEntry {
    list.iter().find(|c| c.asset.ticker == COIN && c.asset.contract.is_some()).unwrap().clone()
}

fn on<'a>(c: &'a CoinEntry, venue: &str) -> &'a Presence {
    c.presence.iter().find(|p| p.venue.0 == venue).unwrap()
}

/// Направления монеты словами: «bingx/USDC>gate».
fn dirs(c: &CoinEntry) -> Vec<String> {
    let side = |v: &str, c: &Cash| if let Cash::Named(t) = c { format!("{v}/{t}") } else { v.to_string() };
    c.directions().iter().map(|d| format!("{}>{}", side(&d.buy_on.0, &d.buy_cash), side(&d.sell_on.0, &d.sell_cash))).collect()
}

fn open(cash: Cash) -> SpotPairState {
    pair(COIN, cash)
}

#[test]
fn two_directions_per_pair() {
    let m = market(vec![open(Cash::Base), open(named("USDC"))], vec![open(Cash::Base)]);
    let c = coin(&registry(&m, quotes(&["USDT", "USDC"]), quotes(&["USDT"])));
    assert_eq!(dirs(&c), ["bingx>gate", "bingx/USDC>gate", "gate>bingx", "gate>bingx/USDC"]);
    // Того же справочника пар, но без списка — направления прежние.
    let one = coin(&registry(&m, "USDT".to_string().into(), "USDT".to_string().into()));
    assert_eq!(dirs(&one), ["bingx>gate", "gate>bingx"]);
    assert!(on(&one, "bingx").more.is_empty() && on(&one, "bingx").base_off.is_empty());
}

#[test]
fn cex_cex_is_product() {
    let both = || vec![open(Cash::Base), open(named("USDC"))];
    let c = coin(&registry(&market(both(), both()), quotes(&["USDT", "USDC"]), quotes(&["USDT", "USDC"])));
    let way = |a: &str, b: &str| vec![format!("{a}>{b}"), format!("{a}>{b}/USDC"), format!("{a}/USDC>{b}"), format!("{a}/USDC>{b}/USDC")];
    assert_eq!(dirs(&c), [way("bingx", "gate"), way("gate", "bingx")].concat());
}

/// Б4: пары к основной валюте у биржи нет — монета торгуется в паре к другой: направление, подписка DEX, причина основной пары видна.
#[test]
fn usdt_only_coin_has_direction() {
    let m = market(vec![open(named("USDC"))], vec![open(Cash::Base)]);
    let c = coin(&registry(&m, quotes(&["USDT", "USDC"]), quotes(&["USDT"])));
    assert_eq!(dirs(&c), ["bingx/USDC>gate", "gate>bingx/USDC"]);
    let p = on(&c, "bingx");
    assert_eq!((p.excluded.clone(), p.base_off.clone()), (vec![], vec![Exclusion::NoSpotBook]));
    assert!(dex_tradable(&c, &[(v("bingx"), VenueKind::Cex)], &m));
    // Направление в основной валюте не торгуется, причина — своей пары.
    let mut d = c.directions()[0].clone();
    d.buy_cash = Cash::Base;
    let why = not_tradable(Some(&c), &d);
    assert!(why.starts_with("на площадке покупки bingx пара к основной валюте биржи закрыта: стакан не пришёл"), "{why}");
    // Без списка монеты на бирже нет, как раньше.
    let one = coin(&registry(&m, "USDT".to_string().into(), "USDT".to_string().into()));
    assert_eq!((dirs(&one).len(), on(&one, "bingx").excluded.clone()), (0, vec![Exclusion::NoSpotBook]));
}

/// Обе пары живут отдельно: закрытая основная не закрывает другую, другая — основную; сторона «только продажа» — своей пары.
#[test]
fn usdc_open_usdt_closed() {
    let off = |mut p: SpotPairState| {
        (p.online, p.status) = (false, 25);
        p
    };
    let list = || quotes(&["USDT", "USDC"]);
    let m = market(vec![off(open(Cash::Base)), open(named("USDC"))], vec![open(Cash::Base)]);
    let c = coin(&registry(&m, list(), quotes(&["USDT"])));
    assert_eq!(dirs(&c), ["bingx/USDC>gate", "gate>bingx/USDC"]);
    assert_eq!(on(&c, "bingx").base_off, [Exclusion::PairNotTrading(25)]);
    let m = market(vec![open(Cash::Base), off(open(named("USDC")))], vec![open(Cash::Base)]);
    let c = coin(&registry(&m, list(), quotes(&["USDT"])));
    assert_eq!(dirs(&c), ["bingx>gate", "gate>bingx"]);
    assert_eq!(on(&c, "bingx").more[0].excluded, [Exclusion::PairNotTrading(25)]);
    let sell_only = SpotPairState { api_buy: false, ..open(named("USDC")) };
    let c = coin(&registry(&market(vec![open(Cash::Base), sell_only], vec![open(Cash::Base)]), list(), quotes(&["USDT"])));
    assert_eq!(dirs(&c), ["bingx>gate", "gate>bingx", "gate>bingx/USDC"]);
    // Закрыты обе — монеты на бирже нет, причина основной пары — как раньше.
    let m = market(vec![off(open(Cash::Base)), off(open(named("USDC")))], vec![open(Cash::Base)]);
    let p = on(&coin(&registry(&m, list(), quotes(&["USDT"]))), "bingx").clone();
    assert_eq!((p.excluded, p.base_off), (vec![Exclusion::PairNotTrading(25)], vec![]));
}

/// К27: пара без канала подписки — со своей причиной, даже если старый стакан ещё в памяти; основная работает.
#[test]
fn pair_without_channel_has_reason() {
    let mut m = market(vec![open(Cash::Base), open(named("USDC"))], vec![open(Cash::Base)]);
    let why = "нет места в каналах: 100 из 100".to_string();
    m.apply(pairs_event("bingx", vec![open(Cash::Base), open(named("USDC"))], vec![(COIN.into(), named("USDC"), why.clone())]));
    let c = coin(&registry(&m, quotes(&["USDT", "USDC"]), quotes(&["USDT"])));
    assert_eq!(dirs(&c), ["bingx>gate", "gate>bingx"]);
    assert_eq!(on(&c, "bingx").more[0].excluded, [Exclusion::NoChannel(why)]);
    let shown = serde_json::to_value(on(&c, "bingx")).unwrap();
    assert_eq!(shown["more"][0]["excluded"][0]["NoChannel"], "нет места в каналах: 100 из 100");
}

/// USD1 — монета с адресом у обеих бирж. В списке биржи она деньги, у другой биржи и вне списка — монета, как раньше.
#[test]
fn list_currency_is_not_a_coin() {
    let m = MarketState::default();
    let at = |q: Quotes| {
        let all = registry(&m, q, "USDT".to_string().into());
        let c = all.into_iter().find(|c| c.asset.ticker == "USD1" && c.asset.contract.is_some()).unwrap();
        c.presence.iter().map(|p| p.venue.0.clone()).collect::<Vec<_>>()
    };
    assert_eq!(at("USDT".to_string().into()), ["bingx", "gate"]);
    assert_eq!(at(quotes(&["USDT", "USD1"])), ["gate"]);
}

#[test]
fn foreign_currency_still_a_coin() {
    let all = registry(&MarketState::default(), quotes(&["USDT", "USDC"]), quotes(&["USDT", "USDC"]));
    let c = all.iter().find(|c| c.asset.ticker == "USD1" && c.asset.contract.is_some()).unwrap();
    assert_eq!(c.presence.len(), 2);
    assert!(!all.iter().any(|c| ["USDT", "USDC"].contains(&c.asset.ticker.as_str())));
}

/// Две пары одной монеты — одна запись биржи, конфликта тикеров нет.
#[test]
fn two_pairs_are_not_conflict() {
    let m = market(vec![open(Cash::Base), open(named("USDC"))], vec![]);
    let c = coin(&registry(&m, quotes(&["USDT", "USDC"]), quotes(&["USDT"])));
    assert_eq!(c.presence.iter().filter(|p| p.venue.0 == "bingx").count(), 1);
    assert!(on(&c, "bingx").excluded.is_empty());
}

/// Основную валюту убрали из списка: новых направлений в ней нет, но идущую сделку биржа доводит.
#[test]
fn removed_main_currency_keeps_running_deals() {
    let m = market(vec![open(Cash::Base), open(named("USDC"))], vec![open(Cash::Base)]);
    let c = coin(&registry(&m, quotes(&["USDC"]), quotes(&["USDT"])));
    assert_eq!(dirs(&c), ["bingx/USDC>gate", "gate>bingx/USDC"]);
    let p = on(&c, "bingx");
    assert_eq!(p.base_off, [Exclusion::NotInList("USDT".into())]);
    assert!(!p.is_open(&Cash::Base) && p.serves(&Cash::Base) && !p.sells(&Cash::Base));
}

/// Ядро на настоящей SQLite: записанные сети, живые пары BingX (USDT, USDC, ZUSD) и Gate (USDT).
async fn core(name: &str) -> Core {
    let mut set: Vec<(&str, Scope, Value)> = vec![];
    for (id, net) in [("bingx", "BEP20"), ("gate", "BSC"), ("coinex", "BSC")] {
        let sc = || Scope::Venue(id.into());
        set.push(("venue.quote_asset", sc(), json!("USDT")));
        set.push(("venue.enabled", sc(), json!(true)));
        set.push(("venue.bsc_network", sc(), json!(net)));
        set.push(("venue.symbols_stale_s", sc(), json!(3600)));
    }
    set.push(("cex_cex.untaxed_ok", Scope::Global, json!(true)));
    let (core, _) = start_with(&dir(&format!("770-registry-{name}")), None, set).await;
    *core.inner.kinds.write().unwrap() = kinds();
    *core.inner.networks.write().unwrap() = networks();
    let bingx = vec![open(Cash::Base), open(named("USDC")), open(named("ZUSD"))];
    for (venue, pairs) in [("bingx", bingx), ("gate", vec![open(Cash::Base)])] {
        let mut m = core.inner.market.write().unwrap();
        for p in &pairs {
            m.apply(book_event(venue, COIN, p.cash.clone()));
        }
        m.apply(pairs_event_at(venue, pairs, vec![], chrono::Utc::now()));
    }
    core
}

async fn list(core: &Core, venue: &str, all: Option<Value>) {
    core.inner.deps.settings.set("venue.quote_list", Scope::Venue(venue.into()), all, "тест").await.unwrap();
}

/// Направления монеты в справочнике ядра, когда их станет столько (не дольше 10 с).
async fn shown(core: &Core, n: usize) -> Vec<String> {
    for _ in 0..500 {
        let coins = core.inner.coins.read().unwrap().clone();
        if let Some(c) = coins.iter().find(|c| c.asset.ticker == COIN)
            && c.directions().len() == n
        {
            return dirs(c);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let coins = core.inner.coins.read().unwrap().clone();
    panic!("ждали {n}: {:?}", coins.iter().find(|c| c.asset.ticker == COIN));
}

/// К4: ZUSD в коде нет. Настройка списка сама пересобирает справочник; валюту убрали — направлений в ней нет.
#[tokio::test]
async fn list_change_rebuilds() {
    let core = core("list").await;
    core.request_rebuild();
    assert_eq!(shown(&core, 2).await, ["bingx>gate", "gate>bingx"]);
    list(&core, "bingx", Some(json!(["USDT", "ZUSD"]))).await;
    assert_eq!(shown(&core, 4).await, ["bingx>gate", "bingx/ZUSD>gate", "gate>bingx", "gate>bingx/ZUSD"]);
    list(&core, "bingx", Some(json!(["USDT", "USDC", "ZUSD"]))).await;
    assert_eq!(shown(&core, 6).await[1..3], ["bingx/USDC>gate", "bingx/ZUSD>gate"]);
    list(&core, "bingx", None).await;
    assert_eq!(shown(&core, 2).await, ["bingx>gate", "gate>bingx"]);
}

/// Адрес валюты списка — из справочника сетей биржи; монета её события получает этот адрес, а не адрес валюты сети.
#[tokio::test]
async fn address_of_second_currency() {
    let core = core("address").await;
    core.request_rebuild();
    shown(&core, 2).await;
    assert!(core.inner.cash_addr.read().unwrap().is_empty(), "без списка — пусто");
    list(&core, "bingx", Some(json!(["USDT", "USD1"]))).await;
    let want = "0x8d0d000ee44948fc98c9b98a4fa4921476f08b0d".parse().unwrap();
    for _ in 0..500 {
        if registry_chains::cash_of(&core, None, "USD1").is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(registry_chains::cash_of(&core, None, "USD1"), Ok(want));
    let e = registry_chains::cash_of(&core, None, "ZUSD").unwrap_err();
    assert!(e.contains("ZUSD"), "{e}");
    let event = Asset { chain: None, ticker: "USD1".into(), contract: None };
    assert_eq!(venue_ticker::asset_back(&core, &v("bingx"), event).contract, Some(want));
}

/// Деньги биржи — её список, основная и USDT; у биржи без списка — одна основная.
#[tokio::test]
async fn money_is_any_list_currency() {
    let core = core("money").await;
    assert_eq!(known(&core, &v("bingx")), ["USDT"]);
    list(&core, "bingx", Some(json!(["USDC", "ZUSD"]))).await;
    assert!(["USDC", "ZUSD", "USDT"].iter().all(|t| is_money(&core, &v("bingx"), t)));
    assert!(!is_money(&core, &v("bingx"), "USD1") && !is_money(&core, &v("gate"), "USDC"));
}

/// CoinEx из решения исключена: список у неё может быть любым, вторую пару ядро ей не даёт.
#[tokio::test]
async fn coinex_gets_no_second_pair() {
    let core = core("coinex").await;
    list(&core, "coinex", Some(json!(["USDT", "USDC"]))).await;
    let q = Quotes::of(&core, &v("coinex")).unwrap();
    assert_eq!(q.list, [(Cash::Base, "USDT".to_string())]);
    list(&core, "gate", Some(json!(["USDT", "USDC"]))).await;
    assert_eq!(Quotes::of(&core, &v("gate")).unwrap().list.len(), 2);
}

/// Временный замок (снимает П7.5): расчёт в другой валюте до сделки не доходит, в основной — проходит замок.
#[tokio::test]
async fn second_currency_does_not_trade_yet() {
    let core = core("lock").await;
    let rec = size_common::Rec::load("770-lock").await;
    let base = size_common::calc::calc(&rec, "10".parse().unwrap());
    for (buy, sell) in [(named("ZUSD"), Cash::Base), (Cash::Base, named("ZUSD"))] {
        let mut calc = base.clone();
        (calc.direction.buy_cash, calc.direction.sell_cash) = (buy, sell);
        assert_eq!(accepted(&core, calc).await, Start::NotTradable("валюта пары ещё не подключена".into()));
    }
    let Start::NotTradable(why) = accepted(&core, base).await else { panic!() };
    assert!(why.contains("нет в рабочем справочнике"), "{why}");
    assert!(core.deals().is_empty());
}
