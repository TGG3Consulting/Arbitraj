//! Файл: core/settlement_unit_refresh.rs
//! Что делает: снимок единиц монеты — фоновое чтение множителя контракта, объявления бирж и подтверждения фактами
//! переводов (вынесено из settlement_unit.rs решением 622 без изменений).
//! Кто вызывает: core/settlement_unit.rs (дочерний модуль), core/engine.rs (start).
//! От чего зависит: settlement_unit.rs (Snapshot, Book), settlement_history.rs, chain.rs, ticker_index.rs, шлюз.
//! Настройки: tax.max_age_s, feed.stale_after_ms (по площадке DEX).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::engine::{Core, lk, rd};
use crate::core::settlement_history as history;
use crate::core::types::{Asset, VenueId};
use crate::settings::read::At;

use super::{Declarations, Snapshot, Sources};

pub(in crate::core) fn start(core: &Core) {
    for d in lk(&core.inner.deals).values() {
        super::observe(core, d);
    }
    let (tx, mut rx) = mpsc::unbounded_channel();
    if core.inner.settlement.queue.set(tx).is_err() {
        return;
    }
    let weak = Arc::downgrade(&core.inner);
    tokio::spawn(async move {
        while let Some(asset) = rx.recv().await {
            let Some(inner) = weak.upgrade() else { break };
            let core = Core { inner };
            let dex = crate::core::chain::dex_of_asset(&core, &asset);
            let result = match &dex {
                Ok(v) => refresh(&core, &asset, v).await,
                Err(e) => Err(e.clone()),
            };
            let mut rows = lk(&core.inner.settlement.rows);
            let row = rows.entry(asset.clone()).or_default();
            row.scheduled = false;
            if result.is_err() {
                row.retry = dex.ok().and_then(|v| refresh_after(&core, &v, false));
            }
        }
    });
}

fn refresh_after(core: &Core, dex: &VenueId, ordinary: bool) -> Option<Instant> {
    let settings = &core.inner.deps.settings;
    if ordinary {
        return settings
            .integer("tax.max_age_s", At::default())
            .ok()
            .and_then(|sec| Instant::now().checked_add(Duration::from_secs(sec)));
    }
    let at = At {
        venue: Some(&dex.0),
        coin: None,
    };
    settings
        .integer("feed.stale_after_ms", at)
        .ok()
        .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)))
}

async fn declarations(core: &Core, asset: &Asset) -> (Declarations, Sources) {
    let places: Vec<_> = {
        let coins = rd(&core.inner.coins);
        crate::core::ticker_index::find(core, &coins, asset)
            .into_iter()
            .flat_map(|c| c.presence.iter())
            .filter_map(|p| {
                p.network
                    .as_ref()
                    .map(|network| (p.venue.clone(), p.ticker.clone(), network.clone()))
            })
            .collect()
    };
    let mut declared = Declarations::new();
    let mut sources = Sources::new();
    for (id, ticker, network) in places {
        let named = Asset {
            ticker,
            ..asset.clone()
        };
        let venue = core.inner.deps.gw.get(&id).await;
        for withdrawal in [true, false] {
            let value = match &venue {
                Ok(v) => v.market_units_per_raw(&named, &network, withdrawal),
                Err(e) => Err(e.message.clone()),
            };
            declared.insert((id.clone(), withdrawal), value);
        }
        if let Ok(venue) = venue {
            sources.insert(id, (venue, named, network));
        }
    }
    (declared, sources)
}

pub(super) async fn refresh(core: &Core, asset: &Asset, dex: &VenueId) -> Result<Snapshot, String> {
    let token = asset.contract.ok_or("нет контракта для проверки единиц")?;
    let venue = core.inner.deps.gw.get(dex).await.map_err(|e| e.message)?;
    let (height, decimals, multiplier) = venue
        .settlement_profile(token)
        .await
        .map_err(|e| e.message)?;
    let (previous, revision, pending, receipts) = {
        let rows = lk(&core.inner.settlement.rows);
        let row = rows.get(asset);
        let prev = row.and_then(|r| r.snapshot.clone());
        let rev = row.map_or(0, |r| r.observations.len());
        let need = multiplier.is_some_and(|m| m != Decimal::ONE)
            && prev.as_ref().is_none_or(|p| {
                p.multiplier != multiplier
                    || p.revision != rev
                    || (p.pending_evidence && p.expires.is_none_or(|t| t <= Instant::now()))
            });
        (
            prev,
            rev,
            need.then(|| row.map(|r| r.observations.clone()).unwrap_or_default()),
            row.map(|r| r.receipts.clone()).unwrap_or_default(),
        )
    };
    let (modes, legacy, pending_evidence) = match pending {
        Some(obs) => {
            let (m, legacy, p) = history::verified(
                core,
                asset,
                multiplier.unwrap_or(Decimal::ONE),
                &obs,
                &receipts,
            )
            .await;
            (Arc::new(m), Arc::new(legacy), p)
        }
        None => previous
            .as_ref()
            .map(|p| (p.modes.clone(), p.legacy.clone(), p.pending_evidence))
            .unwrap_or_default(),
    };
    let (declared, sources) = declarations(core, asset).await;
    let declared = Arc::new(declared);
    let changed = previous.as_ref().is_none_or(|p| {
        p.multiplier != multiplier
            || *p.modes != *modes
            || *p.legacy != *legacy
            || *p.declared != *declared
    });
    let snapshot = Snapshot {
        height,
        decimals,
        multiplier,
        modes,
        legacy,
        declared: declared.clone(),
        sources: Arc::new(sources),
        revision,
        pending_evidence,
        expires: refresh_after(core, dex, multiplier.is_none()),
    };
    {
        let mut rows = lk(&core.inner.settlement.rows);
        let r = rows.entry(asset.clone()).or_default();
        if let Some(newer) = &r.snapshot
            && (newer.height > height || (newer.height == height && newer.revision > revision))
        {
            return Ok(newer.clone());
        }
        r.snapshot = Some(snapshot.clone());
        r.retry = None;
    }
    if changed
        && (previous.is_some()
            || multiplier.is_some_and(|m| m != Decimal::ONE)
            || declared.values().any(|v| matches!(v, Ok(Some(_)))))
    {
        let venues: HashSet<_> = rd(&core.inner.kinds)
            .iter()
            .map(|(v, _)| v.clone())
            .collect();
        crate::core::tick_sched::schedule_set(core, asset.clone(), venues);
    }
    Ok(snapshot)
}
