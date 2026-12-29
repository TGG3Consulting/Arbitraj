//! Файл: venues/binance/symbols_parse.rs
//! Что делает: разбор ответа exchangeInfo Binance в правила пар (SymbolRules) и разбор прав аккаунта (permissions).
//! Кто вызывает: symbols.rs (refresh), tests/binance_real_data.rs.
//! От чего зависит: num.rs, errors.rs, symbols.rs (SymbolRules, коды статуса).
//! Настройки: нет.
//!
//! Официально:
//! - GET /api/v3/exchangeInfo (rest-api «General endpoints») — symbols[]: symbol, status, baseAsset, quoteAsset,
//!   orderTypes, isSpotTradingAllowed, permissionSets («An order can be placed if the account has at least one of the
//!   permissions in each set» — пересказ правила; проверить на живом ответе), filters.
//! - Фильтры https://developers.binance.com/legacy-docs/binance-spot-api-docs/filters — PRICE_FILTER (minPrice,
//!   maxPrice, tickSize; «0» — правило выключено), LOT_SIZE (minQty, maxQty, stepSize), NOTIONAL (minNotional,
//!   maxNotional, applyMinToMarket, applyMaxToMarket), MIN_NOTIONAL (minNotional, applyToMarket), MARKET_LOT_SIZE (maxQty,
//!   stepSize — решение 662). Решение 392 (t180): PERCENT_PRICE / PERCENT_PRICE_BY_SIDE разбираются
//!   в правила коридора (price_band.rs filters); опорную цену (референсная или средняя) читает price_band.rs перед
//!   покупкой; пробный ордер проверки продажи без исполнения (order_rules::check) остаётся страховкой.
//! - GET /api/v3/account — permissions (права аккаунта, например ["SPOT"]).

use std::collections::{HashMap, HashSet};

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Cash;
use crate::gateway::by_pair::ByPair;
use crate::gateway::errors::GatewayResult;

use super::num;
use super::symbols::{SymbolRules, status_code};

/// Права аккаунта из ответа GET /api/v3/account (поле permissions — массив строк). Ошибка BadResponse — нет массива.
pub fn account_permissions(account: &Value) -> GatewayResult<HashSet<String>> {
    Ok(num::arr(account, "permissions")?
        .iter()
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect())
}

/// Справочник по всем нужным валютам (решение 770): основная — как раньше, у другой неразборчивая пара пропускается. Принимает:
/// exchangeInfo, валюты с подписями, права аккаунта. Возвращает: пары и пропущенные. Ошибки: как у parse_list.
pub fn parse_all(
    data: &Value,
    quotes: &[(Cash, String)],
    perms: &HashSet<String>,
) -> GatewayResult<(ByPair<SymbolRules>, Vec<String>)> {
    let (mut map, mut skipped) = (ByPair::default(), vec![]);
    for (cash, quote) in quotes {
        if cash.is_base() {
            map.add(cash, parse_list(data, quote, perms)?);
            continue;
        }
        let (got, bad) = parse_other(data, quote, perms)?;
        map.add(cash, got);
        skipped.extend(bad);
    }
    Ok((map, skipped))
}

/// Разбор exchangeInfo: пары с котируемой монетой quote (ключ — тикер монеты). perms — права аккаунта.
/// Ошибка BadResponse — нет symbols или у пары нет обязательных полей.
pub fn parse_list(
    data: &Value,
    quote: &str,
    perms: &HashSet<String>,
) -> GatewayResult<HashMap<String, SymbolRules>> {
    of_quote(data, quote)?.map(|s| pair(s, perms)).collect()
}

/// То же по другой валюте (решение 770): пара с неразборчивым полем не роняет справочник, а пропускается. Возвращает: пары и
/// пропущенные — «символ: причина». Ошибка BadResponse — нет symbols.
pub fn parse_other(
    data: &Value,
    quote: &str,
    perms: &HashSet<String>,
) -> GatewayResult<(HashMap<String, SymbolRules>, Vec<String>)> {
    let (mut map, mut skipped) = (HashMap::new(), vec![]);
    for s in of_quote(data, quote)? {
        match pair(s, perms) {
            Ok((ticker, r)) => {
                map.insert(ticker, r);
            }
            Err(e) => skipped.push(format!("{}: {}", num::text_opt(s, "symbol").unwrap_or_default(), e.message)),
        }
    }
    Ok((map, skipped))
}

/// Строки пар с котируемой монетой quote. Ошибка BadResponse — нет symbols.
fn of_quote<'a>(data: &'a Value, quote: &'a str) -> GatewayResult<impl Iterator<Item = &'a Value>> {
    let rows = num::arr(data, "symbols")?.iter();
    Ok(rows.filter(move |s| num::text_opt(s, "quoteAsset").as_deref() == Some(quote)))
}

/// Пара справочника: тикер монеты и правила. Ошибка BadResponse — нет обязательных полей.
fn pair(s: &Value, perms: &HashSet<String>) -> GatewayResult<(String, SymbolRules)> {
    Ok((num::text(s, "baseAsset")?, parse(s, perms)?))
}

/// Разбор одной пары. Ошибка BadResponse — нет symbol/status или фильтр не число.
fn parse(s: &Value, perms: &HashSet<String>) -> GatewayResult<SymbolRules> {
    let symbol = num::text(s, "symbol")?;
    let status_text = num::text(s, "status")?;
    let spot_ok = matches!(s.get("isSpotTradingAllowed"), Some(Value::Bool(true)));
    let perm_ok = permission_ok(s, perms);
    let f = |kind: &str| filter(s, kind);
    let price = f("PRICE_FILTER");
    let lot = f("LOT_SIZE");
    let notional = f("NOTIONAL");
    let min_notional = f("MIN_NOTIONAL");
    let market = f("MARKET_LOT_SIZE");
    // Решение 662: неразборчивый рыночный предел — «неизвестен», флага нет — «действует»: справочник не отбрасывается.
    let market_dec = |name: &str| field_dec(market, name).filter(|d| *d > Decimal::ZERO);
    let flag = |v: Option<&Value>, name: &str| {
        v.and_then(|v| v.get(name))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    };
    // Минимум суммы берётся из NOTIONAL, его нет — из MIN_NOTIONAL: флаг — того же фильтра.
    let own_min = field_dec(notional, "minNotional").is_some_and(|d| !d.is_zero());
    let min_to_market = if own_min {
        flag(notional, "applyMinToMarket")
    } else {
        flag(min_notional, "applyToMarket")
    };
    let field = |v: Option<&Value>, name: &str| -> GatewayResult<Option<Decimal>> {
        match v {
            // «0» в фильтре — правило выключено (filters.md): не ограничение.
            Some(v) => Ok(num::dec_opt(v, name)?.filter(|d| !d.is_zero())),
            None => Ok(None),
        }
    };
    Ok(SymbolRules {
        tick_size: field(price, "tickSize")?.unwrap_or(Decimal::ZERO),
        min_price: field(price, "minPrice")?,
        max_price: field(price, "maxPrice")?,
        step_size: field(lot, "stepSize")?.unwrap_or(Decimal::ZERO),
        min_qty: field(lot, "minQty")?,
        max_qty: field(lot, "maxQty")?,
        min_notional: field(notional, "minNotional")?.or(field(min_notional, "minNotional")?),
        max_notional: field(notional, "maxNotional")?,
        market_max_qty: market_dec("maxQty"),
        market_step: market_dec("stepSize"),
        min_to_market,
        max_to_market: flag(notional, "applyMaxToMarket"),
        status: status_code(&status_text),
        status_text,
        api_buy: spot_ok && perm_ok,
        api_sell: spot_ok && perm_ok,
        order_types: s.get("orderTypes").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        }),
        price_bands: super::price_band::filters(f)?,
        symbol,
    })
}

/// Число поля фильтра. None — фильтра или поля нет, не число. Ошибок нет.
fn field_dec(v: Option<&Value>, name: &str) -> Option<Decimal> {
    v?.get(name).and_then(num::to_dec)
}

/// Фильтр пары по filterType. None — фильтра нет. Ошибок нет.
fn filter<'a>(s: &'a Value, kind: &str) -> Option<&'a Value> {
    s.get("filters")?
        .as_array()?
        .iter()
        .find(|f| f.get("filterType").and_then(Value::as_str) == Some(kind))
}

/// Права аккаунта покрывают permissionSets пары: в каждом наборе есть хотя бы одно право аккаунта. Поля нет или это
/// не массив массивов — false (торговли через API нет, причина видна в SpotPairs). Ошибок нет.
pub fn permission_ok(s: &Value, perms: &HashSet<String>) -> bool {
    let Some(sets) = s.get("permissionSets").and_then(Value::as_array) else {
        return false;
    };
    sets.iter().all(|set| {
        set.as_array().is_some_and(|items| {
            items
                .iter()
                .any(|p| p.as_str().is_some_and(|p| perms.contains(p)))
        })
    })
}
