//! Gate F rows copied from tests/data/cex_samples_2026_11_04/gate_spot_currencies.json.
//! Parse the two withdrawal networks and run the actual recovery candidate selector.
use super::*;
use crate::core::{
    engine::wr,
    registry::{CoinEntry, Presence},
    types::Direction,
};
use crate::gateway::contract::VenueKind;
use crate::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};

#[tokio::test]
async fn one_gate_market_exposes_only_the_running_recovery_networks() {
    let tmp = std::env::temp_dir().join(format!(
        "arb-relay-net-{}",
        super::super::ids::uuid_v4().unwrap()
    ));
    std::fs::create_dir(&tmp).unwrap();
    let core = super::super::test_core::open(&tmp).await;
    let gate = VenueId("gate".into());
    let bsc = VenueId("bsc_dex".into());
    let base = VenueId("base_dex".into());
    let other = VenueId("poloniex".into());
    *wr(&core.inner.kinds) = vec![
        (gate.clone(), VenueKind::Cex),
        (other.clone(), VenueKind::Cex),
        (bsc.clone(), VenueKind::Dex),
        (base.clone(), VenueKind::Dex),
    ];
    for (v, chain) in [(&bsc, "bsc"), (&base, "base")] {
        core.inner
            .deps
            .settings
            .set(
                "dex.chain",
                Scope::Venue(v.0.clone()),
                Some(json!(chain)),
                "test",
            )
            .await
            .unwrap();
    }
    core.inner
        .deps
        .settings
        .set(
            "dex.default_chain",
            Scope::Global,
            Some(json!("bsc")),
            "test",
        )
        .await
        .unwrap();
    let body: Value = serde_json::from_str(include_str!(
        "../../tests/data/recovery_route_2026-12-02/gate_f.json"
    ))
    .unwrap();
    let mut rows = Vec::new();
    for (network, tag) in [
        ("BSC", None),
        ("BASEEVM", Some(crate::core::types::ChainId("base".into()))),
    ] {
        let parsed = crate::venues::gate::networks_parse::parse_networks(
            &body,
            &json!([]),
            network,
            &gate,
            true,
            &Default::default(),
            &|_| None,
        )
        .unwrap();
        let mut row = parsed
            .list
            .into_iter()
            .find(|r| r.network == network)
            .unwrap();
        row.asset.chain = tag;
        let asset = row.asset.clone();
        let presence = Presence {
            venue: gate.clone(),
            ticker: asset.ticker.clone(),
            network: Some(row.network.clone()),
            can_receive: row.deposit_enabled,
            can_send: row.withdraw_enabled,
            can_buy: true,
            can_sell: true,
            excluded: vec![],
            info: Some(row),
            via: None,
            more: vec![],
            base_off: vec![],
        };
        rows.push(CoinEntry {
            asset,
            presence: vec![presence],
            block: None,
            problem: None,
            wait: None,
            cex_cex: None,
            cex_cex_off: vec![],
            cex_cex_deny: vec![],
        });
    }
    let mut d = Deal::new(
        "gate-F".into(),
        Direction {
            asset: rows[0].asset.clone(),
            buy_on: gate.clone(),
            sell_on: other,
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        },
        Value::Null,
        Decimal::ZERO,
    );
    let second = rows[1].asset.clone();
    *wr(&core.inner.tickers) = super::super::ticker_index::index_of(&rows);
    wr(&core.inner.coins).live = std::sync::Arc::new(rows);
    lk(&core.inner.risk).mode = super::super::risk::Mode::Running;
    assert_eq!(
        assets(&core, &d),
        vec![d.direction.asset.clone(), second.clone()]
    );
    lk(&core.inner.risk)
        .chain_off
        .insert("base".into(), "operator".into());
    assert_eq!(assets(&core, &d), vec![d.direction.asset.clone()]);
    lk(&core.inner.risk).chain_off.clear();
    d.direction.buy_on = bsc;
    assert_eq!(assets(&core, &d), vec![d.direction.asset.clone()]);
    drop(core);
    let _ = std::fs::remove_dir_all(tmp);
}
