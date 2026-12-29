//! Файл: venues/phemex/sell_limit.rs
//! Что делает: решение 688 — нижний предел цены лимитной продажи Phemex сейчас: последняя сделка × sellPriceLowerLimitPct / 100.
//! Читается ТОЛЬКО после отказа 11055, одним запросом; вход, расчёт и ручные кнопки его не читают.
//! Кто вызывает: mod.rs trade (через venues/band_sell.rs).
//! От чего зависит: symbols.rs (sell_low_pct, масштаб цены), rest.rs (публичный GET), num.rs, gateway/price_band.rs.
//! Настройки: нет.
//!
//! Официально:
//! - https://phemex.com/announcements/upgrade-to-spot-trading-order-placement (30.03.2022): «the sell price cannot be lower than
//!   90% of the latest transaction price»;
//! - доля пары — sellPriceLowerLimitPct в /public/products (в ответах 90 и 50, в процентах); описания поля в документации нет;
//! - Query Recent Trades GET /md/trade?symbol= (github.com/phemex/phemex-api-docs, Public-Spot-API-en.md): result.trades —
//!   [timestamp в наносекундах, side, priceEp «Scaled trade price», size]. Порядок строк не описан — берётся наибольшее время.

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Pair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::PriceBand;

use super::ctx::Ctx;
use super::symbols::Symbols;
use super::{errors, num, rest};

/// Путь последних сделок (документация — шапка).
const PATH: &str = "/md/trade";

/// Что делает: предел пары сейчас. Принимает: окружение, справочник пар, пару. Возвращает: None — доли у пары нет (запроса
/// нет). Ошибки: BadResponse — пары нет, сделок нет или ответ не разобран; сбои запроса — rest.rs.
pub async fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<PriceBand>> {
    let r = symbols.rules(ctx, &on.ticker, on.cash())?;
    let Some(pct) = r.sell_low_pct else {
        return Ok(None);
    };
    let v = rest::public(ctx, PATH, vec![("symbol", r.symbol.clone())], false).await?;
    let last = last_price(&v, r.price_scale)
        .ok_or_else(|| errors::bad("md/trade: нет цены последней сделки", &v.to_string()))?;
    Ok(Some(PriceBand {
        sell_min: Some(last * pct / Decimal::ONE_HUNDRED),
        note: format!("Phemex {}: последняя сделка {last} × {pct} %", r.symbol),
        ..PriceBand::default()
    }))
}

/// Цена сделки с наибольшим временем. Принимает: result, масштаб цены. None — сделок нет или цена не больше нуля. Ошибок нет.
pub fn last_price(v: &Value, scale: u32) -> Option<Decimal> {
    let rows = v.get("trades")?.as_array()?.iter();
    let rows = rows.filter_map(|r| Some((num::to_int(r.get(0)?)?, num::to_int(r.get(2)?)?)));
    let (_, price) = rows.max_by_key(|r| r.0)?;
    num::unscale(price, scale).filter(|p| *p > Decimal::ZERO)
}
