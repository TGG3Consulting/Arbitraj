//! Файл: tests/multicur_registry_common/live.rs
//! Что делает: решение 770 — ядро на настоящей SQLite: записанные сети BingX и Gate, пары RWA у BingX к USDT, USDC и ZUSD, у Gate к USDT;
//! CoinEx — сети Gate. Площадок в реестре шлюза нет: подписка до биржи не доходит.
//! Кто вызывает: tests/multicur_registry_770.rs, tests/multicur_subscribe_770.rs. От чего зависит: tests/usdt_return_common.

#[path = "../usdt_return_common/mod.rs"]
pub mod base;

use arb::core::Core;
use arb::core::types::{Cash, VenueId};
use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use serde_json::{Value, json};

use super::{book_event, networks, pair, pairs_event_at, v};
use base::{dir, start_with};

/// Монета записи с одним адресом у обеих бирж.
pub const COIN: &str = "RWA";

pub fn kinds() -> Vec<(VenueId, VenueKind)> {
    vec![(v("bingx"), VenueKind::Cex), (v("gate"), VenueKind::Cex)]
}

pub async fn core(name: &str) -> Core {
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
    let mut nets = networks();
    nets.insert(v("coinex"), nets[&v("gate")].clone());
    *core.inner.networks.write().unwrap() = nets;
    let named = |t: &str| Cash::Named(t.into());
    pairs(&core, "bingx", vec![(COIN, Cash::Base), (COIN, named("USDC")), (COIN, named("ZUSD"))]);
    pairs(&core, "gate", vec![(COIN, Cash::Base)]);
    core
}

/// Пары биржи — открытые, со стаканом; прежний список биржи заменяется.
pub fn pairs(core: &Core, venue: &str, all: Vec<(&str, Cash)>) {
    let mut m = core.inner.market.write().unwrap();
    for (t, cash) in &all {
        m.apply(book_event(venue, t, cash.clone()));
    }
    let states = all.into_iter().map(|(t, cash)| pair(t, cash)).collect();
    m.apply(pairs_event_at(venue, states, vec![], chrono::Utc::now()));
}

/// Список валют биржи — записью человека; None — удалён.
pub async fn list(core: &Core, venue: &str, all: Option<Value>) {
    core.inner.deps.settings.set("venue.quote_list", Scope::Venue(venue.into()), all, "тест").await.unwrap();
}
