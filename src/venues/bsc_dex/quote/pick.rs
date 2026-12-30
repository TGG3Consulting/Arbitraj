//! Файл: venues/bsc_dex/quote/pick.rs
//! Что делает: выбор лучшей из двух котировок одной стороны — сначала больше исполнимое количество, затем лучше итог
//! в USDT после газа (продажа — больше получим, покупка — меньше отдадим). Газ в USDT — продажей суммы газа в BNB
//! в пул «BNB — USDT» реестра (монета или промежуточная с тикером BNB); нет такого пула — сравнение без газа.
//! Кто вызывает: quote/mod.rs (прямой пул против пути через промежуточную), quote/smart_quote.rs (умный против Uniswap);
//! gas_usdt — ещё best_of/extra.rs (решение 123).
//! От чего зависит: quote/rate.rs (best_in), pools/registry.rs (pair_arcs), tokens.rs, num.rs.
//! Настройки: нет своих.
//!
//! Газ BSC на сделку — доли цента; сравнение без газа, когда пула BNB нет, — вопрос Тиграну в Issue #7 (шаг 1e).

use rust_decimal::Decimal;

use crate::core::types::{Quote, Side};

use super::super::num;
use super::Quoting;

/// Больший итог из двух котировок. Ошибок нет.
pub async fn pick(q: &Quoting, a: Quote, b: Quote, side: Side, usdt_dec: u8) -> Quote {
    if a.fillable_qty != b.fillable_qty {
        return if a.fillable_qty > b.fillable_qty {
            a
        } else {
            b
        };
    }
    let (ga, gb) = match (
        gas_usdt(q, &a, usdt_dec).await,
        gas_usdt(q, &b, usdt_dec).await,
    ) {
        (Some(x), Some(y)) => (x, y),
        _ => (Decimal::ZERO, Decimal::ZERO),
    };
    let (va, vb) = (a.avg_price * a.fillable_qty, b.avg_price * b.fillable_qty);
    let a_better = match side {
        Side::Sell => va - ga >= vb - gb,
        Side::Buy => va + ga <= vb + gb,
    };
    if a_better { a } else { b }
}

/// Затраты котировки в BNB (не в цене), переведённые в USDT по пулу «BNB — USDT» реестра. None — нет пула.
/// Решение 123: открыта для best_of/extra.rs (газ обеих котировок «лучшего из двух»).
pub async fn gas_usdt(q: &Quoting, x: &Quote, usdt_dec: u8) -> Option<Decimal> {
    let ctx = &q.ctx;
    let usdt = q.tokens.usdt(ctx).ok()?;
    // Решение 416: тикер газа — dex.gas_ticker площадки (gas_ticker.rs); не задана — газа не перевести (None).
    let gas_t = super::super::gas_ticker::read(ctx).ok()?;
    let bnb: Decimal = x
        .costs
        .iter()
        .filter(|c| c.asset == gas_t && !c.in_price)
        .map(|c| c.amount)
        .sum();
    // Решение 211: пулы BNB — по адресу обёртки нативной монеты (dex.native_wrapped, решение 62), не по тикеру.
    let wbnb = super::super::exec::native::wrapped(ctx)?.1;
    if usdt == wbnb
        && ctx
            .text("venue.quote_asset")
            .is_ok_and(|quote| super::vista_pricing::cash(ctx, &quote, usdt))
    {
        return Some(bnb);
    }
    // Аудит 28.11.2026 (rest_18, J): пулы «обёртка — расчётная» — индексом пары (pair_arcs), лучший выход среди
    // достоверных (rate::best_in), как route_gas.rs; знаки обёртки нативной монеты — num::BNB_DECIMALS (18).
    let units = num::to_units(bnb, num::BNB_DECIMALS)?;
    let pools = q.reg.pair_arcs(wbnb, usdt);
    if pools.is_empty() && q.tokens.home().usdt(ctx).is_ok_and(|d| d != usdt) {
        // Решение 770: продажа за валюту R — газ через расчётную монету площадки.
        let d = q.tokens.home().usdt(ctx).ok()?;
        let paid = super::rate::best_in(ctx, &q.reg.pair_arcs(wbnb, d), wbnb, wbnb, units).ok()?;
        let out = super::rate::best_in(ctx, &super::rate::bridge_pools(&q.reg, usdt, d), usdt, d, paid).ok()?;
        return num::to_decimal(out, usdt_dec);
    }
    let out = super::rate::best_in(ctx, &pools, wbnb, wbnb, units).ok()?;
    num::to_decimal(out, usdt_dec)
}
