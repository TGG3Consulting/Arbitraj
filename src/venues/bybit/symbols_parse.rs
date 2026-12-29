//! Файл: venues/bybit/symbols_parse.rs
//! Что делает: разбор ответа GET /v5/market/instruments-info?category=spot в правила пар (SymbolRules).
//! Кто вызывает: symbols.rs (refresh), tests/bybit_real_data.rs.
//! От чего зависит: num.rs, errors.rs, symbols.rs (SymbolRules, status_code).
//! Настройки: нет.
//!
//! Официальная документация «Get Instruments Info» https://bybit-exchange.github.io/docs/v5/market/instrument, вкладка
//! Spot: list[] — symbol, baseCoin, quoteCoin, status (enum: PreLaunch, PendingOpen, Trading, Delivering, Closed;
//! «Spot has Trading only»), lotSizeFilter.basePrecision («The precision of base coin» — шаг количества, пример
//! "0.000001"), lotSizeFilter.minOrderAmt («Minimum order amount»), lotSizeFilter.maxLimitOrderQty («Maximum Limit order
//! quantity»), lotSizeFilter.maxMarketOrderQty («Maximum Market order quantity», решение 662), priceFilter.tickSize («The step to increase/reduce order price»). minOrderQty — «deprecated, no longer
//! check», maxOrderAmt — «deprecated, no longer check»: не применяются. «Spot does not support pagination».

use std::collections::HashMap;

use serde_json::Value;

use crate::gateway::errors::GatewayResult;

use super::num;
use super::symbols::{SymbolRules, status_code};

/// Разбор instruments-info: пары с котируемой монетой quote (ключ — тикер монеты).
/// Ошибка BadResponse — нет list или у пары нет обязательных полей.
pub fn parse_list(data: &Value, quote: &str) -> GatewayResult<HashMap<String, SymbolRules>> {
    of_quote(data, quote)?.map(|s| pair(s)).collect()
}

/// То же по другой валюте (решение 770): пара с неразборчивым полем не роняет справочник, а пропускается. Возвращает: пары и
/// пропущенные — «символ: причина». Ошибка BadResponse — нет list.
pub fn parse_other(data: &Value, quote: &str) -> GatewayResult<(HashMap<String, SymbolRules>, Vec<String>)> {
    let (mut map, mut skipped) = (HashMap::new(), vec![]);
    for s in of_quote(data, quote)? {
        match pair(s) {
            Ok((ticker, r)) => {
                map.insert(ticker, r);
            }
            Err(e) => skipped.push(format!("{}: {}", num::text_opt(s, "symbol").unwrap_or_default(), e.message)),
        }
    }
    Ok((map, skipped))
}

/// Строки пар с котируемой монетой quote. Ошибка BadResponse — нет list.
fn of_quote<'a>(data: &'a Value, quote: &'a str) -> GatewayResult<impl Iterator<Item = &'a Value>> {
    let rows = num::arr(data, "list")?.iter();
    Ok(rows.filter(move |s| num::text_opt(s, "quoteCoin").as_deref() == Some(quote)))
}

/// Пара справочника: тикер монеты и правила. Ошибка BadResponse — нет обязательных полей.
fn pair(s: &Value) -> GatewayResult<(String, SymbolRules)> {
    Ok((num::text(s, "baseCoin")?, parse(s)?))
}

/// Разбор одной пары. Ошибка BadResponse — нет обязательных полей.
fn parse(s: &Value) -> GatewayResult<SymbolRules> {
    let lot = s
        .get("lotSizeFilter")
        .ok_or_else(|| super::errors::bad("нет lotSizeFilter", &s.to_string()))?;
    let price = s
        .get("priceFilter")
        .ok_or_else(|| super::errors::bad("нет priceFilter", &s.to_string()))?;
    let status = num::text(s, "status")?;
    Ok(SymbolRules {
        symbol: num::text(s, "symbol")?,
        tick_size: num::dec(price, "tickSize")?,
        step_size: num::dec(lot, "basePrecision")?,
        min_notional: num::dec_opt(lot, "minOrderAmt")?,
        max_qty: num::dec_opt(lot, "maxLimitOrderQty")?,
        // Неразборчивый рыночный предел — «неизвестен»: справочник пар из-за него не отбрасывается.
        market_max_qty: lot.get("maxMarketOrderQty").and_then(num::to_dec),
        status: status_code(&status),
        status_text: status,
    })
}
