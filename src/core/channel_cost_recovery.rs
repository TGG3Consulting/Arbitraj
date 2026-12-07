//! Recovery of paid channel costs in completed transactions. The adapter commits the native receipt;
//! the core owns the USD posting and links it to its original deal exactly once.
use super::{
    deal::{Deal, Step},
    engine::Core,
    types::{CostKind, VenueId},
};
use alloy_primitives::B256;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub const PENDING: &str = "channel_cost_post_pending";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Charge {
    pub deal: String,
    pub venue: VenueId,
    pub hash: B256,
    pub account: Option<String>,
    pub asset: super::types::Asset,
    pub gas: Decimal,
    pub tip: Decimal,
    pub rate: Decimal,
    pub separate: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Applied {
    #[serde(default)]
    pub regular: BTreeMap<B256, Amounts>,
    #[serde(default)]
    pub recovered: BTreeMap<B256, Posting>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Posting {
    pub gas_usdt: Decimal,
    pub tip_usdt: Decimal,
    pub receipt: Charge,
    pub provisional: Option<Decimal>,
    pub baseline: Option<Decimal>,
    pub day: chrono::NaiveDate,
    #[serde(default)]
    pub booked_day: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Amounts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<Decimal>,
    pub gas: Decimal,
    pub tip: Decimal,
}

pub fn charged(d: &mut Deal, hash: B256, gas: bool, amount: Decimal) {
    if amount <= Decimal::ZERO {
        return;
    }
    let ledger = d.channel_costs.get_or_insert_with(Default::default);
    let v = ledger.regular.entry(hash).or_default();
    if gas {
        v.gas = v.gas.max(amount);
    } else {
        v.tip = v.tip.max(amount);
    }
}

pub(super) fn rate_for(d: &Deal, hash: B256) -> Option<Decimal> {
    let booked = &d.channel_costs.as_ref()?.regular;
    booked.get(&hash).and_then(|a| a.rate).or_else(|| {
        d.buy
            .iter()
            .chain(&d.sells)
            .filter_map(|r| r.chain.as_ref())
            .find(|t| t.tip_hash == Some(hash))
            .and_then(|t| booked.get(&t.hash)?.rate)
    })
}
pub(super) fn remember_rate(d: &mut Deal, hash: B256, rate: Option<Decimal>) {
    if let Some(rate) = rate.filter(|v| *v > Decimal::ZERO)
        && let Some(v) = d
            .channel_costs
            .as_mut()
            .and_then(|a| a.regular.get_mut(&hash))
    {
        v.rate.get_or_insert(rate);
    }
}
fn covered(d: &Deal, c: &Charge) -> Amounts {
    d.channel_costs
        .as_ref()
        .and_then(|f| f.regular.get(&c.hash))
        .copied()
        .unwrap_or_default()
}

fn spend(d: &mut Deal, p: &Posting) {
    super::deal_book::spend(
        d,
        if p.receipt.separate {
            CostKind::ChannelTip
        } else {
            CostKind::Gas
        },
        p.gas_usdt,
    );
    super::deal_book::spend(d, CostKind::ChannelTip, p.tip_usdt);
    if let Some(v) = d.result_usd.as_mut() {
        *v -= p.gas_usdt + p.tip_usdt;
    }
    if let (Some(b), Some(t)) = (p.baseline, p.provisional)
        && d.provisional_usd == Some(b)
    {
        d.provisional_usd = Some(t);
    }
    if p.booked_day {
        super::deal_book::day(
            d,
            p.day,
            if p.provisional.is_some() {
                super::deal_book::DayPart::Estimate
            } else {
                super::deal_book::DayPart::Fact
            },
            -(p.gas_usdt + p.tip_usdt),
            "подтверждённая квитанция газа и чаевых",
        );
    }
    d.channel_costs
        .get_or_insert_with(Default::default)
        .recovered
        .insert(p.receipt.hash, p.clone());
}

pub(super) fn merge(incoming: &mut Deal, prev: &Deal) -> bool {
    let Some(prior) = prev.channel_costs.as_deref() else {
        return false;
    };
    let mut changed = false;
    for (hash, p) in &prior.recovered {
        if !incoming
            .channel_costs
            .as_ref()
            .is_some_and(|a| a.recovered.contains_key(hash))
            && let Some(mut delta) = remaining(incoming, &p.receipt)
        {
            delta.day = p.day;
            delta.booked_day = p.booked_day;
            spend(incoming, &delta);
            changed = true;
        }
    }
    changed
}

pub(super) fn terminal(d: &Deal) -> bool {
    matches!(
        d.step,
        Step::Closed | Step::Halted | Step::TakenOver | Step::WaitingHuman
    )
}

/// A primary outcome already accounted through trade_ops/fills always wins. Only independently proved costs are posted.
fn posting(d: &mut Deal, c: &Charge) -> Option<Posting> {
    if !terminal(d) {
        return None;
    }
    if c.deal != d.id
        || c.venue != d.direction.buy_on
            && c.venue != d.direction.sell_on
            && c.venue != d.at
            && d.relay_route.as_ref().is_none_or(|r| r.to != c.venue)
        || c.account.as_deref() != d.dex_account.as_ref().map(|a| a.0.as_str())
        || d.asset_at(&c.venue) != &c.asset
    {
        return None;
    }
    let p = remaining(d, c)?;
    spend(d, &p);
    if !p.gas_usdt.is_zero() || !p.tip_usdt.is_zero() {
        d.note(format!(
            "Подтверждённая квитанция {}: газ {} и чаевые {} в монете сети, в затраты {} USDT",
            c.hash,
            c.gas,
            c.tip,
            p.gas_usdt + p.tip_usdt
        ));
    }
    Some(p)
}

fn remaining(d: &Deal, c: &Charge) -> Option<Posting> {
    let known = covered(d, c);
    if known.gas > c.gas || known.tip > c.tip {
        return None;
    }
    if c.rate <= Decimal::ZERO || c.gas < Decimal::ZERO || c.tip < Decimal::ZERO {
        return None;
    }
    let gas = c.gas.checked_sub(known.gas)?.checked_mul(c.rate)?;
    let tip = c.tip.checked_sub(known.tip)?.checked_mul(c.rate)?;
    let baseline = d.provisional_usd;
    let p = Posting {
        gas_usdt: gas,
        tip_usdt: tip,
        receipt: c.clone(),
        day: chrono::Utc::now().date_naive(),
        booked_day: d.result_usd.is_some() || d.provisional_usd.is_some(),
        baseline,
        provisional: baseline.and_then(|v| v.checked_sub(gas + tip)),
    };
    Some(p)
}

#[path = "channel_cost_worker.rs"]
mod worker;
pub(super) use worker::{protect, start, watch};
#[path = "channel_cost_day.rs"]
mod day;

pub(in crate::core) use day::DayCost;
