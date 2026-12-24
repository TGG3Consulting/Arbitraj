//! Единицы конкретных торговых площадок и конкретной сети. Данные контракта
//! не определяют единицу биржевого ордера или депозита. Подтверждение площадки
//! используется только для операции, для которой сверены исполнение и перевод.
//! Решение 622: дочерние модули settlement_unit_{refresh, confirm, pick}.rs — вынесено без изменений.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use rust_decimal::Decimal;
use tokio::sync::mpsc;

use super::engine::{Core, lk, rd};
use super::settlement_history::{self as history, Basis, Modes, Observation};
use super::types::{Asset, Direction, VenueId};
pub use super::unit_ratio::UnitRatio;
#[cfg(test)]
#[path = "settlement_legacy_replay.rs"]
mod legacy_replay;
#[path = "settlement_unit_confirm.rs"]
mod confirm;
#[path = "settlement_unit_pick.rs"]
mod picked;
#[path = "settlement_unit_refresh.rs"]
mod refresh;
pub(super) use confirm::{confirmed, confirmed_cached, interpreted_legacy, observe};
pub(super) use picked::pick;
pub(super) use refresh::start;
use crate::gateway::contract::VenueKind;

type Sources = HashMap<VenueId, (Arc<dyn crate::gateway::contract::Venue>, Asset, String)>;
type Declarations = HashMap<(VenueId, bool), Result<Option<Decimal>, String>>;

#[derive(Clone)]
struct Snapshot {
    height: u64,
    decimals: u8,
    multiplier: Option<Decimal>,
    modes: Arc<Modes>,
    legacy: Arc<history::Legacy>,
    declared: Arc<Declarations>,
    sources: Arc<Sources>,
    revision: usize,
    expires: Option<Instant>,
    pending_evidence: bool,
}

#[derive(Default)]
struct Record {
    snapshot: Option<Snapshot>,
    observations: Vec<Observation>,
    receipts: Arc<history::Receipts>,
    scheduled: bool,
    retry: Option<Instant>,
}

#[derive(Default)]
pub struct Book {
    rows: Mutex<HashMap<Asset, Record>>,
    queue: OnceLock<mpsc::UnboundedSender<Asset>>,
}

fn leg(
    snapshot: &Snapshot,
    v: &VenueId,
    kind: VenueKind,
    withdrawal: bool,
    owner: Option<Decimal>,
) -> Result<Decimal, String> {
    let m = snapshot.multiplier.unwrap_or(Decimal::ONE);
    if kind == VenueKind::Dex {
        return Ok(Decimal::ONE);
    }
    let key = (v.clone(), withdrawal);
    let fresh;
    let declared = if let Some((venue, asset, network)) = snapshot.sources.get(v) {
        fresh = venue.market_units_per_raw(asset, network, withdrawal)?;
        &fresh
    } else {
        snapshot
            .declared
            .get(&key)
            .ok_or_else(|| {
                format!(
                    "{}: нет подтверждённой строки сети для проверки единиц",
                    v.0
                )
            })?
            .as_ref()
            .map_err(Clone::clone)?
    };
    let declared = pick(v, withdrawal, *declared, owner)?;
    if let Some(unit) = &declared {
        if *unit <= Decimal::ZERO {
            return Err(format!("{}: недопустимая единица площадки", v.0));
        }
        if m == Decimal::ONE {
            return Ok(*unit);
        }
        let observed = match snapshot.modes.get(&key) {
            Some(Basis::Raw) => Some(Decimal::ONE),
            Some(Basis::Display) => Some(m),
            _ => None,
        };
        if observed == Some(*unit) {
            return Ok(*unit);
        }
        return Err(format!(
            "{}: сочетание биржевого лота {unit} и множителя контракта {m} требует сверки перевода",
            v.0
        ));
    }
    if m == Decimal::ONE {
        return Ok(Decimal::ONE);
    }
    match snapshot.modes.get(&(v.clone(), withdrawal)) {
        Some(Basis::Display) => Ok(m),
        Some(Basis::Raw) => Ok(Decimal::ONE),
        _ => Err(format!(
            "{}: единица спота и {} по этому контракту не подтверждена для коэффициента {m}",
            v.0,
            if withdrawal {
                "вывода"
            } else {
                "зачисления"
            }
        )),
    }
}

fn route(core: &Core, d: &Direction, s: &Snapshot) -> Result<UnitRatio, String> {
    let owner = |v: &VenueId| super::ticker_units::of(core, v, &d.asset);
    let a = leg(
        s,
        &d.buy_on,
        super::trade_ops::kind(core, &d.buy_on)?,
        true,
        owner(&d.buy_on),
    )?;
    let b = leg(
        s,
        &d.sell_on,
        super::trade_ops::kind(core, &d.sell_on)?,
        false,
        owner(&d.sell_on),
    )?;
    if a == Decimal::ONE && b == Decimal::ONE {
        return Ok(UnitRatio::IDENTITY);
    }
    Ok(UnitRatio {
        buy_per_raw: a,
        sell_per_raw: b,
        raw_decimals: Some(s.decimals),
    })
}

/// В расчёте только память. Для ещё неизвестного контракта запускается чтение независимо
/// от знака первого спреда; подтверждение при входе обязательно до выставления ордера.
pub fn ratio(core: &Core, d: &Direction) -> Result<UnitRatio, String> {
    let mut rows = lk(&core.inner.settlement.rows);
    let r = rows.entry(d.asset.clone()).or_default();
    let now = Instant::now();
    let due = r
        .snapshot
        .as_ref()
        .is_none_or(|s| s.expires.is_some_and(|t| now >= t) || s.revision != r.observations.len());
    if due
        && !r.scheduled
        && r.retry.is_none_or(|t| now >= t)
        && let Some(q) = core.inner.settlement.queue.get()
    {
        r.scheduled = q.send(d.asset.clone()).is_ok();
    }
    let snap = r.snapshot.clone();
    drop(rows);
    if let Some(s) = snap {
        return route(core, d, &s);
    }
    let pair = {
        let index = rd(&core.inner.tickers);
        index
            .declared_unit(&d.buy_on, &d.asset, true)
            .and_then(|buy| Ok((buy, index.declared_unit(&d.sell_on, &d.asset, false)?)))
    };
    // Решение 561: ранний путь — тот же порядок API → владелец → 1 (pick), число владельца — только память.
    let pair = pair.and_then(|(buy, sell)| {
        let owner = |v: &VenueId| super::ticker_units::of(core, v, &d.asset);
        Ok((
            pick(&d.buy_on, true, buy, owner(&d.buy_on))?,
            pick(&d.sell_on, false, sell, owner(&d.sell_on))?,
        ))
    });
    match pair {
        Ok((buy, sell)) => Ok(UnitRatio {
            buy_per_raw: buy.unwrap_or(Decimal::ONE),
            sell_per_raw: sell.unwrap_or(Decimal::ONE),
            raw_decimals: None,
        }),
        Err(_) if super::native::is_native(core, &d.asset) => Ok(UnitRatio::IDENTITY),
        Err(e) => Err(e),
    }
}
