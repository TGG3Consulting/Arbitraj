//! Файл: venues/bsc_dex/quote/native_gas.rs
//! Что делает: затрата WrapGas котировки нативной монеты BNB (решение 62): газ WRAP_ETH (продажа) или UNWRAP_WETH
//! (покупка) в той же транзакции сверх газа обмена токеном WBNB — замер пробы нативной монеты (check/native_probe.rs)
//! в пуле стороны BNB каждой доли (продажа — первый пул, покупка — последний); обёртка одна на транзакцию — берётся
//! наибольший замер долей. Не измерено — котировки нет («не торгуем вслепую»). Графовый маршрут бандлом (решение 122
//! R3): обёртка — в execute каждого Universal Router бандла, поэтому газ = сумма по роутерам наибольшего замера их долей.
//! Решение 272: маршрут через исполнитель v2 (executeNative) — одна транзакция: наибольший замер долей; замер пулов,
//! через которые BNB идёт только исполнителем, — check/native_probe_exec.rs (не измерен — CoinNotChecked, как раньше).
//! Кто вызывает: quote/mod.rs.
//! От чего зависит: check/state.rs, exec/native.rs, pools/families.rs (classify), pools/registry.rs, num.rs, core/types.
//! Настройки: через exec/native.rs — dex.native_ticker, dex.native_wrapped [bsc_dex]; dex.universal_router [DEX]
//! (группировка долей графового маршрута по роутеру).

use alloy_primitives::{Address, U256};

use crate::core::types::{Cost, CostKind, Quote, RouteMode, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::exec::native;
use super::super::num;
use super::super::pools::families;
use super::Quoting;

/// Затрата газа обёртки и её единицы газа. Принимает: котировку (маршрут), цену газа (wei).
/// Возвращает: None — монета не нативная. Ошибки: CoinNotChecked (газ обёртки не измерен или проба не прошла — причина),
/// Internal (нет маршрута), BadResponse (число).
pub fn cost(q: &Quoting, quote: &Quote, gas_wei: U256) -> GatewayResult<Option<(Cost, u64)>> {
    let ctx = &q.ctx;
    if !native::is_native(ctx, &quote.asset) {
        return Ok(None);
    }
    let route = quote
        .route
        .as_ref()
        .ok_or_else(|| ctx.err(ErrorCode::Internal, "у котировки нет маршрута"))?;
    if route.legs.len() == 1
        && route.legs[0].hops.len() == 1
        && q.reg.entry(&route.legs[0].hops[0].pool).is_some_and(|e| {
            super::vista_pricing::is_vista(&e)
                || (route.mode == crate::core::types::RouteMode::Direct
                    && super::vista_pricing::native_router(&e))
        })
    {
        return Ok(None);
    }
    // Наибольший замер по каждому роутеру (графовый маршрут) или один на всю транзакцию (прямой/умный, исполнитель).
    let via_exec = matches!(
        super::super::exec::executor::takes(ctx, &q.reg, route, true),
        Ok(Some(_))
    );
    let mut per: Vec<(Option<Address>, u64)> = Vec::new();
    for leg in &route.legs {
        let hop = match quote.side {
            Side::Sell => leg.hops.first(),
            Side::Buy => leg.hops.last(),
        }
        .ok_or_else(|| ctx.err(ErrorCode::Internal, "в доле нет пула"))?;
        let g = match q.checks.pool(&hop.pool).wrap_gas {
            Some(Ok((buy, sell))) => match quote.side {
                Side::Buy => buy,
                Side::Sell => sell,
            },
            Some(Err(why)) => {
                return Err(ctx.err(
                    ErrorCode::CoinNotChecked,
                    format!(
                        "{}: проба WRAP/UNWRAP не прошла — {why}",
                        quote.asset.ticker
                    ),
                ));
            }
            None => {
                return Err(ctx.err(
                    ErrorCode::CoinNotChecked,
                    format!(
                        "{}: газ обёртки (WRAP/UNWRAP) ещё не измерен",
                        quote.asset.ticker
                    ),
                ));
            }
        };
        // Роутер не читается (форк без UR) — такая доля в бандл с BNB не идёт (quote/graph_exec.rs); считаем её одной
        // группой «без роутера», чтобы котировка не падала.
        // Решение 272: маршрут идёт через исполнитель (executeNative) — одна транзакция, одна обёртка: одна группа.
        let router = (route.mode == RouteMode::Graph && !via_exec)
            .then(|| families::classify(ctx, &hop.family).ok())
            .flatten()
            .and_then(|f| ctx.dex_addr("dex.universal_router", f.id).ok());
        match per.iter_mut().find(|(r, _)| *r == router) {
            Some((_, u)) => *u = (*u).max(g),
            None => per.push((router, g)),
        }
    }
    let units: u64 = per.iter().map(|(_, u)| u).sum();
    let wei = gas_wei.saturating_mul(U256::from(units));
    let bnb = num::to_decimal(wei, num::BNB_DECIMALS).ok_or_else(|| {
        ctx.err(
            ErrorCode::BadResponse,
            format!(
                "Газ обёртки {wei} wei не переводится в {}",
                super::super::gas_ticker::label(ctx)
            ),
        )
    })?;
    // Решение 416: тикер газа — dex.gas_ticker площадки (gas_ticker.rs).
    let gas_t = super::super::gas_ticker::read(ctx)?;
    Ok(Some((
        Cost::new(CostKind::WrapGas, bnb, &gas_t, false),
        units,
    )))
}
