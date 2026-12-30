//! The exact transfer priced for the Telegram recovery action. The venue account
//! identifies the fungible spot position; the contract identifies the transfer.
use serde::{Deserialize, Serialize};

use super::{
    deal::Deal,
    engine::{Core, lk, rd},
};
use crate::core::types::{Asset, DexAccountId, VenueId};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub from: VenueId,
    pub to: VenueId,
    pub asset: Asset,
    pub source_ticker: String,
    pub target_ticker: String,
    pub source_network: String,
    pub target_network: String,
    pub wallet: Option<DexAccountId>,
}

#[derive(Clone, Copy)]
pub(super) enum Policy {
    Manual,
    Automatic,
}

impl Policy {
    pub(super) fn allows(self, core: &Core, deal: &Deal, route: &Route) -> bool {
        let (targets, _) = match self {
            Self::Manual => super::manual_relay_targets::targets_for(core, deal, &route.asset),
            Self::Automatic => super::relay::targets_for(core, deal, &route.asset),
        };
        targets.contains(&route.to) && super::registry_sync::enabled(core, &route.to)
    }
}

impl Route {
    pub(super) fn resolve(
        core: &Core,
        deal: &Deal,
        to: &VenueId,
        asset: &Asset,
    ) -> Result<Self, String> {
        Ok(Self {
            from: deal.at.clone(),
            to: to.clone(),
            asset: asset.clone(),
            source_ticker: super::venue_ticker::ticker_on(core, asset, &deal.at),
            target_ticker: super::venue_ticker::ticker_on(core, asset, to),
            source_network: super::transfers::network(core, asset, &deal.at)?,
            target_network: super::precheck_deposit::target_on(core, asset, to)?.net,
            wallet: super::manual_price_exec::wallet(core, deal, to)?,
        })
    }
}

/// Other contracts must be two network rows of the same market at the exchange
/// holding the position. DEX-origin deals retain their original chain.
pub(super) fn assets(core: &Core, deal: &Deal) -> Vec<Asset> {
    let held = deal.held_asset();
    let mut out = vec![held.clone()];
    if [&deal.at, &deal.direction.buy_on, &deal.direction.sell_on]
        .iter()
        .any(|v| super::daily_venue::is_dex(core, &v.0))
    {
        return out;
    }
    let chains = super::chain_run::chains(core);
    if chains.is_empty() {
        return out;
    }
    let (running, off) = {
        let r = lk(&core.inner.risk);
        (r.mode == super::risk::Mode::Running, r.chain_off.clone())
    };
    if !running {
        return out;
    }
    let coins = rd(&core.inner.coins);
    let Some(source) = super::ticker_index::find(core, &coins, held).and_then(|e| e.at(&deal.at))
    else {
        return out;
    };
    let Some(row) = &source.info else { return out };
    if row.asset.contract.is_none() || row.asset != *held || row.asset.ticker != source.ticker {
        return out;
    }
    let candidates: Vec<_> = rd(&core.inner.tickers)
        .book_assets(&deal.at, &source.ticker)
        .collect();
    for asset in candidates {
        if out.contains(&asset) || asset.contract.is_none() {
            continue;
        }
        let Ok(chain) = super::chain::of_core(core, &asset) else {
            continue;
        };
        if !chains.contains(&chain) || off.contains_key(&chain.0) {
            continue;
        }
        let entry = super::ticker_index::find(core, &coins, &asset);
        if entry.and_then(|e| e.at(&deal.at)).is_some_and(|p| {
            p.ticker == source.ticker
                && p.can_send
                && p.info.as_ref().is_some_and(|i| {
                    i.asset == asset && i.asset.ticker == source.ticker && i.withdraw_enabled
                })
        }) {
            out.push(asset);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{ChainId, Direction};
    use rust_decimal::Decimal;
    use serde_json::Value;

    #[test]
    fn gate_base_route_survives_restart_without_changing_purchase_direction() {
        let record: Value =
            serde_json::from_str(include_str!("../../tests/data/base_usdc_gate_market.json"))
                .unwrap();
        let row = &record["network"]["chains"][0];
        let gate = VenueId("gate".into());
        let source = VenueId("source".into());
        let asset = Asset {
            chain: Some(ChainId("base".into())),
            contract: Some(row["addr"].as_str().unwrap().parse().unwrap()),
            ticker: record["pair"]["base"].as_str().unwrap().into(),
        };
        let route = Route {
            from: source.clone(),
            to: gate.clone(),
            asset: asset.clone(),
            source_ticker: asset.ticker.clone(),
            target_ticker: asset.ticker.clone(),
            source_network: "base".into(),
            target_network: row["name"].as_str().unwrap().into(),
            wallet: None,
        };
        let original = Asset {
            chain: None,
            contract: None,
            ticker: asset.ticker.clone(),
        };
        let direction = Direction {
            asset: original.clone(),
            buy_on: source,
            sell_on: gate,
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        };
        let mut deal = Deal::new("replay".into(), direction, Value::Null, Decimal::ZERO);
        let reload =
            |d: &Deal| serde_json::from_value::<Deal>(serde_json::to_value(d).unwrap()).unwrap();
        assert_eq!(reload(&deal).held_asset(), &original);
        deal.relay_route = Some(Box::new(route.clone()));
        let mut pending = reload(&deal);
        assert_eq!(pending.held_asset(), &original);
        assert_eq!(pending.relay_route.take().as_deref(), Some(&route));
        pending.position_asset = Some(Box::new(asset.clone()));
        let credited = reload(&pending);
        assert_eq!(credited.held_asset(), &asset);
        assert_eq!(credited.direction.asset, original);
        let mut changed = route.clone();
        changed.target_network = changed.source_network.clone();
        assert_ne!(changed, route);
    }
}

#[cfg(test)]
#[path = "recovery_route_network_tests.rs"]
mod networks;
