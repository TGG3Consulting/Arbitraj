//! Комиссия, округление и газ возврата будущей выручки в расчёте ручной продажи.
use super::dirctx_venue::quote_network;
use super::engine::Core;
use crate::core::types::{CoinNetworkInfo, DexAccountId, VenueId};
use crate::gateway::contract::VenueKind;
use rust_decimal::Decimal;

// Return costs for proceeds that the proposed sale would produce. Balances and holds
// are checked by the actual transfer after the sale; the USDT need not exist yet.
// Решение 770: `unit` — валюта сети сделки и её K; None — валюта одна.
pub(super) async fn cost(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    wallet: Option<&DexAccountId>,
    budget: Decimal,
    cargo: super::cash_return::Cargo<'_>,
    unit: Option<&crate::core::types::Unit>,
) -> Result<Decimal, String> {
    if from == to {
        return Ok(Decimal::ZERO);
    }
    // Решение 533: возврат выручки сделки биржа ↔ биржа — по сети её монеты (own).
    let usdt = super::cash_return::route_in(core, from, to, cargo.own, cargo.cur)?;
    let net = super::transfers::network(core, &usdt, from)?;
    super::net_ready::withdraw(core, from, &usdt, &net)?;
    let (arrives, costs) = if super::trade_ops::kind(core, from)? == VenueKind::Cex {
        let info = quote_network(core, from, &usdt.ticker, &net)
            .ok_or_else(|| format!("{}: нет данных о выводе {} ({net})", from.0, usdt.ticker))?;
        super::dirctx_venue::fresh(core, &info)?;
        if !info.withdraw_enabled {
            return Err(format!("{}: вывод {} ({net}) закрыт", from.0, usdt.ticker));
        }
        (projected_cex_receipt(&info, budget)?, Vec::new())
    } else {
        let wallet = wallet.ok_or("не определён кошелёк возврата USDT")?;
        let adapter = core
            .inner
            .deps
            .gw
            .get_as(from, Some(wallet))
            .await
            .map_err(|e| e.message)?;
        let costs = adapter
            .withdraw_cost(&usdt, &net, budget)
            .await
            .map_err(|e| e.message)?;
        let paid: Decimal = costs
            .iter()
            .filter(|c| !c.in_price && c.asset == usdt.ticker)
            .map(|c| c.amount)
            .sum();
        (budget - paid, costs)
    };
    if arrives <= Decimal::ZERO {
        return Err(format!(
            "{}: выручка не покрывает комиссию возврата {}",
            from.0, usdt.ticker
        ));
    }
    if super::trade_ops::kind(core, to)? == VenueKind::Cex {
        let target = super::precheck_deposit::target_on(core, &usdt, to)?;
        let dest = quote_network(core, to, &target.on.ticker, &target.net).ok_or_else(|| {
            format!(
                "{}: нет данных о депозите {} ({})",
                to.0, target.on.ticker, target.net
            )
        })?;
        super::dirctx_venue::fresh(core, &dest)?;
        if !dest.deposit_enabled {
            return Err(format!(
                "{}: депозит {} ({}) закрыт",
                to.0, target.on.ticker, target.net
            ));
        }
        let min = super::cash_transfer_check::deposit_min_known(
            &to.0,
            &target.on.ticker,
            &target.net,
            dest.deposit_min,
        )?;
        if arrives < min {
            return Err(format!(
                "{}: придёт {arrives} {}, минимум {min}",
                to.0, target.on.ticker
            ));
        }
    }
    // Решение 770: другая валюта — ушло по K отправителя, дошло по K получателя.
    let k = |v: &VenueId| match (cargo.cur, unit) {
        (Some(cur), Some(u)) => u.rates.ratio(v, cur).map(|k| k.unwrap_or(Decimal::ONE)).map_err(|no| no.to_string()),
        _ => Ok(Decimal::ONE),
    };
    let mut cost = budget * k(from)? - arrives * k(to)?;
    for charge in costs
        .iter()
        .filter(|c| !c.in_price && c.asset != usdt.ticker)
    {
        let coin = if cargo.cur.is_some() { "" } else { usdt.ticker.as_str() };
        cost += super::fills::usdt_in(core, from, coin, Decimal::ONE, charge, unit).await?;
    }
    Ok(cost)
}

/// Решение 770, судья 31.12 (критик П7.2, В4): сколько монет дойдёт на биржу и её минимум депозита, если дойдёт меньше: вывод такая сумма прошла бы, а получатель мог бы её не
/// зачислить. Комиссия отправителя не известна или его справочник устарел — сверяется вся сумма: дойти больше отправленного не может (первый ответ — None). None — дойдёт
/// достаточно, получатель — кошелёк DEX или его минимум не известен: тогда, как раньше, решает биржа. Принимает: отправителя, получателя, монету перевода, сумму. Только память. Ошибок нет.
pub(super) fn below_deposit(core: &Core, from: &VenueId, to: &VenueId, asset: &crate::core::types::Asset, budget: Decimal) -> Option<(Option<Decimal>, Decimal)> {
    let min = deposit_min(core, to, asset)?;
    let fee = || {
        let net = super::transfers::network(core, asset, from).ok()?;
        let info = quote_network(core, from, &asset.ticker, &net)?;
        super::dirctx_venue::fresh(core, &info).ok()?;
        projected_cex_receipt(&info, budget).ok()
    };
    // Перевод с кошелька монет не удерживает: газ — отдельно.
    let arrives = if super::trade_ops::kind(core, from).ok()? == VenueKind::Cex { fee() } else { Some(budget) };
    (arrives.unwrap_or(budget) < min).then_some((arrives, min))
}

/// Минимум депозита монеты на бирже. None — получатель не биржа, строки нет, она устарела или минимума в ней нет. Ошибок нет.
fn deposit_min(core: &Core, to: &VenueId, asset: &crate::core::types::Asset) -> Option<Decimal> {
    if super::trade_ops::kind(core, to) != Ok(VenueKind::Cex) {
        return None;
    }
    let target = super::precheck_deposit::target_on(core, asset, to).ok()?;
    let dest = quote_network(core, to, &target.on.ticker, &target.net)?;
    super::dirctx_venue::fresh(core, &dest).ok()?;
    dest.deposit_min
}

/// Решение 770: сумма, которую биржа не выведет, потому что она мала: меньше минимума вывода, не покрывает комиссию или придёт меньше минимума депозита. Нет —
/// проходит, вывод не с биржи или правил сети в справочнике нет: тогда отказ cost — не из-за суммы. Только память. Ошибок нет.
pub(super) fn too_small(core: &Core, from: &VenueId, to: &VenueId, budget: Decimal, cargo: super::cash_return::Cargo<'_>) -> bool {
    small(core, from, to, budget, cargo).unwrap_or(false)
}

/// None — правил не прочитать. Ошибок нет.
fn small(core: &Core, from: &VenueId, to: &VenueId, budget: Decimal, cargo: super::cash_return::Cargo<'_>) -> Option<bool> {
    use super::size::Fail;
    if super::trade_ops::kind(core, from) != Ok(VenueKind::Cex) {
        return None;
    }
    let asset = super::cash_return::route_in(core, from, to, cargo.own, cargo.cur).ok()?;
    let net = super::transfers::network(core, &asset, from).ok()?;
    let info = quote_network(core, from, &asset.ticker, &net)?;
    let arrives = match super::withdraw_amount::for_network(budget, Some(&info)) {
        Ok(Some(x)) => x.wire,
        Ok(None) => {
            let amount = super::costs_withdraw::floor_precision(budget, Some(&info));
            match super::costs_withdraw::cex_return_fee(&info, amount) {
                Ok(fee) => amount - fee.amount,
                Err(e) => return Some(matches!(e, Fail::TooSmall(_))),
            }
        }
        Err(e) => return Some(matches!(e, Fail::TooSmall(_))),
    };
    if arrives <= Decimal::ZERO {
        return Some(true);
    }
    Some(arrives < deposit_min(core, to, &asset)?)
}

fn projected_cex_receipt(info: &CoinNetworkInfo, budget: Decimal) -> Result<Decimal, String> {
    if let Some(amount) =
        super::withdraw_amount::for_network(budget, Some(info)).map_err(|e| e.to_string())?
    {
        return Ok(amount.wire);
    }
    let amount = super::costs_withdraw::floor_precision(budget, Some(info));
    let fee = super::costs_withdraw::cex_return_fee(info, amount).map_err(|e| e.to_string())?;
    Ok(amount - fee.amount)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::Asset;
    fn info(external: bool) -> CoinNetworkInfo {
        CoinNetworkInfo {
            venue: VenueId("cex".into()),
            asset: Asset {
                chain: None,
                contract: None,
                ticker: "USDT".into(),
            },
            network: "BSC".into(),
            deposit_enabled: true,
            withdraw_enabled: true,
            withdraw_fee: Some(Decimal::new(15, 1)),
            withdraw_fee_pct: None,
            use_net_withdrawal_budget: external,
            withdraw_min: Some(5.into()),
            withdraw_max: Some(10.into()),
            deposit_min: None,
            deposit_confirmations: None,
            withdraw_precision: Some(0),
            withdraw_step: None,
            updated_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn models_fixed_fee_rounding_and_limits_using_exchange_wire_convention() {
        let gross = info(false);
        let external = info(true);
        // Ordinary exchange rounds the gross down to 9, then deducts 1.5.
        assert_eq!(
            projected_cex_receipt(&gross, Decimal::new(99, 1)).unwrap(),
            Decimal::new(75, 1)
        );
        // HTX deducts the fee first, then rounds the on-chain amount down.
        assert_eq!(
            projected_cex_receipt(&external, Decimal::new(99, 1)).unwrap(),
            8.into()
        );
        assert!(projected_cex_receipt(&external, 6.into()).is_err());
        assert!(projected_cex_receipt(&gross, 13.into()).is_err());
        let unknown = CoinNetworkInfo {
            withdraw_fee: None,
            ..gross
        };
        assert!(projected_cex_receipt(&unknown, 9.into()).is_err());
    }
}
