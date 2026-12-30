//! Файл: venues/xt/sell_limit.rs
//! Что делает: решение 688 — границы цены лимитного ордера XT от последней сделки: правило пары PROTECTION_LIMIT (symbols_parse.rs
//! price_band) × цена последней сделки. Читается ТОЛЬКО после отказа продажи по цене, одним запросом; вход, расчёт и кнопки его
//! не читают. Отличие от price_band.rs: там опора — ticker/price, а что его `p` — последняя сделка, документация не говорит.
//! Кто вызывает: mod.rs trade (через venues/band_sell.rs).
//! От чего зависит: symbols.rs (правила пары), rest.rs (публичный GET), num.rs, gateway/price_band.rs.
//! Настройки: нет.
//!
//! Официально:
//! - https://doc.xt.com/docs/spot/Market/GetSymbolInformation: «sell order: … price >= latestPrice-latestPrice*
//!   sellPriceLimitCoefficient», «latestPrice is the latest transaction price»;
//! - последние сделки GET /v4/public/trade/recent?symbol= (10/s/ip): p «trade price», t «trade time». Порядок строк не описан —
//!   берётся наибольшее время.

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Pair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::PriceBand;

use super::ctx::Ctx;
use super::symbols::Symbols;
use super::{errors, num, rest};

/// Путь последних сделок (документация — шапка).
const PATH: &str = "/v4/public/trade/recent";

/// Что делает: границы пары сейчас. Принимает: окружение, справочник пар, пару. Возвращает: None — у пары нет PROTECTION_LIMIT
/// (запроса нет). Ошибки: BadResponse — пары нет, сделок нет или ответ не разобран; сбои запроса — rest.rs.
pub async fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<PriceBand>> {
    let r = symbols.rules(ctx, &on.ticker, on.cash())?;
    let Some(rule) = r.price_band else {
        return Ok(None);
    };
    let v = rest::public(ctx, PATH, vec![("symbol", r.symbol.clone())]).await?;
    let last = last_price(&v)
        .ok_or_else(|| errors::bad("trade/recent: нет цены последней сделки", &v.to_string()))?;
    Ok(Some(rule.at(Some(last), format!("XT {}: последняя сделка {last}", r.symbol))))
}

/// Цена сделки с наибольшим временем. Принимает: result. None — сделок нет или цена не больше нуля. Ошибок нет.
pub fn last_price(v: &Value) -> Option<Decimal> {
    let rows = v.as_array()?.iter();
    let rows = rows.filter_map(|r| Some((num::to_dec(r.get("t")?)?, num::to_dec(r.get("p")?)?)));
    rows.max_by_key(|r| r.0).map(|r| r.1).filter(|p| *p > Decimal::ZERO)
}
