//! Файл: core/settlement_unit_confirm.rs
//! Что делает: подтверждённая единица для входа в сделку — из свежего снимка (confirmed_cached) или с чтением
//! (confirmed), подтверждение старых выводов (interpreted_legacy)
//! и запись фактов переводов сделок (observe). Вынесено из settlement_unit.rs решением 622 без
//! изменений.
//! Кто вызывает: ядро через core/settlement_unit.rs (дочерний модуль).
//! От чего зависит: settlement_unit.rs (route, Book), settlement_unit_refresh.rs, native.rs, trade_ops.rs, chain.rs.
//! Настройки: нет.

use std::time::Instant;

use crate::core::engine::{Core, lk, rd};
use crate::core::settlement_history as history;
use crate::core::types::{Direction, VenueId};
use crate::gateway::contract::VenueKind;

use super::refresh::refresh;
use super::{UnitRatio, route};

pub(in crate::core) fn observe(core: &Core, deal: &crate::core::deal::Deal) {
    if deal.transfers.len() < 2 {
        return;
    }
    let dir = &deal.direction;
    let kinds = rd(&core.inner.kinds);
    let Some((dex, _)) = kinds
        .iter()
        .find(|(v, k)| *k == VenueKind::Dex && (v == &dir.buy_on || v == &dir.sell_on))
    else {
        return;
    };
    let Some(fact) = history::observed(deal, dex) else {
        return;
    };
    drop(kinds);
    let mut rows = lk(&core.inner.settlement.rows);
    let r = rows.entry(dir.asset.clone()).or_default();
    if !r.observations.contains(&fact) {
        r.observations.push(fact);
        r.retry = None;
    }
}

pub(in crate::core) fn confirmed_cached(core: &Core, d: &Direction) -> Result<UnitRatio, String> {
    if crate::core::native::is_native(core, &d.asset)
        || (crate::core::trade_ops::kind(core, &d.buy_on)? == VenueKind::Dex
            && crate::core::trade_ops::kind(core, &d.sell_on)? == VenueKind::Dex)
    {
        return Ok(UnitRatio::IDENTITY);
    }
    let now = Instant::now();
    let snap = {
        let rows = lk(&core.inner.settlement.rows);
        let record = rows
            .get(&d.asset)
            .ok_or("нет подтверждённого снимка единиц")?;
        record
            .snapshot
            .as_ref()
            .filter(|s| {
                s.expires.is_none_or(|t| t > now) && s.revision == record.observations.len()
            })
            .cloned()
            .ok_or("ожидается свежий снимок единиц")?
    };
    route(core, d, &snap)
}

/// Подтверждения берутся из опубликованного снимка. Здесь нет постановки задания или сетевого вызова.
pub(in crate::core) fn interpreted_legacy(
    core: &Core,
    seen: &crate::core::withdraw_seen::Seen,
    to: Option<&VenueId>,
) -> history::Interpretation {
    let rows = lk(&core.inner.settlement.rows);
    rows.get(&seen.asset)
        .and_then(|row| {
            row.snapshot
                .as_ref()
                .filter(|s| s.revision == row.observations.len())
        })
        .map_or(history::Interpretation::Unknown, |s| {
            s.legacy.interpreted(seen, to)
        })
}

pub(in crate::core) async fn confirmed(core: &Core, d: &Direction) -> Result<UnitRatio, String> {
    if crate::core::native::is_native(core, &d.asset) {
        return Ok(UnitRatio::IDENTITY);
    }
    let a = crate::core::trade_ops::kind(core, &d.buy_on)?;
    let b = crate::core::trade_ops::kind(core, &d.sell_on)?;
    let dex = match (a, b) {
        (VenueKind::Dex, VenueKind::Dex) => return Ok(UnitRatio::IDENTITY),
        (VenueKind::Dex, _) => d.buy_on.clone(),
        (_, VenueKind::Dex) => d.sell_on.clone(),
        _ => crate::core::chain::dex_of_asset(core, &d.asset)?,
    };
    let snap = refresh(core, &d.asset, &dex).await?;
    route(core, d, &snap)
}
