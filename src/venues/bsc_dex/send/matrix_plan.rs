//! Price one mutually exclusive atomic payment against the admitted swap.
use super::super::{ctx::Ctx, num};
use super::ready::Ready;
use crate::gateway::tip_budget::ProfitBudget;
use crate::settings::{scope::Scope, tip_matrix::Matrix};
use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Payment {
    pub recipient: Address,
    pub amount_wei: U256,
    pub extra_gas: u64,
    pub max_cost_usdt: Decimal,
}

pub fn quote(
    ctx: &Ctx,
    ready: &Ready,
    budget: ProfitBudget,
    gas_price_cap: U256,
    extra_gas: u64,
) -> Option<Payment> {
    if !ready.ch.tips || Instant::now() >= budget.expires {
        return None;
    }
    let at = Scope::Channel(ready.ch.id.into());
    let (table, recipient) = ctx.settings.channel_payment(&at)?;
    calculate(&table, recipient, budget, gas_price_cap, extra_gas)
}
/// Whole wei purchasable within a USDT bound. Integer division always rounds down.
fn affordable_wei(usdt: Decimal, rate: Decimal) -> Option<U256> {
    if usdt < Decimal::ZERO || rate <= Decimal::ZERO {
        return None;
    }
    let exp = 18 + rate.scale() as i32 - usdt.scale() as i32;
    let unit = U256::from(10).checked_pow(U256::from(exp.unsigned_abs()))?;
    let numerator = U256::from(usdt.mantissa().unsigned_abs());
    let denominator = U256::from(rate.mantissa().unsigned_abs());
    if exp >= 0 {
        Some(numerator.checked_mul(unit)? / denominator)
    } else {
        Some(numerator / denominator.checked_mul(unit)?)
    }
}

fn calculate(
    table: &Matrix,
    recipient: Address,
    budget: ProfitBudget,
    price: U256,
    gas: u64,
) -> Option<Payment> {
    let rate = budget.native_usdt.filter(|v| *v > Decimal::ZERO)?;
    if recipient == Address::ZERO || gas == 0 || price.is_zero() {
        return None;
    }
    let tip = table.tip_usdt(budget.profit_usdt);
    let amount = affordable_wei(tip, rate)?;
    let room = budget.profit_usdt.checked_sub(budget.min_usdt)?;
    let max_debit = affordable_wei(
        budget
            .rate_capacity_usdt
            .map_or(room, |depth| room.min(depth)),
        rate,
    )?;
    if amount.is_zero() {
        return None;
    }
    let debit = amount.checked_add(price.checked_mul(U256::from(gas))?)?;
    if debit > max_debit {
        return None;
    }
    let cost = num::to_decimal(debit, num::BNB_DECIMALS)?.checked_mul(rate)?;
    if budget.profit_usdt.checked_sub(cost)? < budget.min_usdt {
        return None;
    }
    Some(Payment {
        recipient,
        amount_wei: amount,
        extra_gas: gas,
        max_cost_usdt: cost,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserves_profit_floor_with_maximum_transfer_gas() {
        let matrix = Matrix::parse(
            &json!([{"from":"0","to":"10","pct":"1"},{"from":"10","to":null,"pct":"2"}]),
        )
        .unwrap();
        let addr = Address::repeat_byte(9);
        let mut budget = ProfitBudget {
            planned_gross: None,
            rate_capacity_usdt: None,
            profit_usdt: Decimal::TEN,
            min_usdt: Decimal::new(979, 2),
            native_usdt: Some(Decimal::from(1000)),
            expires: Instant::now() + std::time::Duration::from_secs(1),
        };
        let price = U256::from(1_000_000_000_u64);
        let pay = calculate(&matrix, addr, budget, price, 10_000).unwrap();
        assert_eq!(pay.amount_wei, U256::from(200_000_000_000_000_u64));
        assert_eq!(pay.max_cost_usdt, Decimal::new(21, 2));
        // Only the maximum debit needs quoted depth, even though the profit is 10 USDT.
        budget.rate_capacity_usdt = Some(Decimal::new(21, 2));
        assert!(calculate(&matrix, addr, budget, price, 10_000).is_some());
        budget.rate_capacity_usdt = Some(Decimal::new(20, 2));
        assert!(calculate(&matrix, addr, budget, price, 10_000).is_none());
        budget.rate_capacity_usdt = None;
        budget.min_usdt += Decimal::new(1, 5);
        assert!(calculate(&matrix, addr, budget, price, 10_000).is_none());
        budget.native_usdt = None;
        assert!(calculate(&matrix, addr, budget, price, 10_000).is_none());
    }
}
