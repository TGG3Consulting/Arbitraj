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
    let st = &ctx.settings;
    if !st
        .flag_in("channel.tip_matrix_enabled", &at)
        .unwrap_or(false)
    {
        return None;
    }
    let table = Matrix::parse(&st.get_exact("channel.tip_matrix", &at)?).ok()?;
    let recipient = st.address_in("channel.tip_address", &at).ok()?;
    calculate(&table, recipient, budget, gas_price_cap, extra_gas)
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
    let amount = num::to_units(tip.checked_div(rate)?, num::BNB_DECIMALS)?;
    if amount.is_zero() {
        return None;
    }
    let debit = amount.checked_add(price.checked_mul(U256::from(gas))?)?;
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
            profit_usdt: Decimal::TEN,
            min_usdt: Decimal::new(979, 2),
            native_usdt: Some(Decimal::from(1000)),
            expires: Instant::now() + std::time::Duration::from_secs(1),
        };
        let price = U256::from(1_000_000_000_u64);
        let pay = calculate(&matrix, addr, budget, price, 10_000).unwrap();
        assert_eq!(pay.amount_wei, U256::from(200_000_000_000_000_u64));
        assert_eq!(pay.max_cost_usdt, Decimal::new(21, 2));
        budget.min_usdt += Decimal::new(1, 5);
        assert!(calculate(&matrix, addr, budget, price, 10_000).is_none());
        budget.native_usdt = None;
        assert!(calculate(&matrix, addr, budget, price, 10_000).is_none());
    }
}
