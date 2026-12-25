//! Файл: venues/bitget/symbols_parse.rs
//! Что делает: разбор ответа GET /api/v2/spot/public/symbols Bitget в правила пар (SymbolRules).
//! Кто вызывает: symbols.rs (refresh), tests/bitget_real_data.rs.
//! От чего зависит: num.rs, symbols.rs (SymbolRules, статусы).
//! Настройки: нет (котируемую монету передаёт symbols.rs).
//!
//! Официально — Get Symbol Info https://www.bitget.com/docs/catalog/classic-spot-market/classic-spot-market#get-symbol-info:
//! symbol, baseCoin, quoteCoin, pricePrecision «Price precision», quantityPrecision «Amount precision», quotePrecision,
//! status («offline», «gray», «online», «halt»), minTradeUSDT «Minimum trading volume (USDT)», buyLimitPriceRatio /
//! sellLimitPriceRatio, takerFeeRate / makerFeeRate (ставки по умолчанию — ставка ключа берётся в fees.rs),
//! minTradeAmount / maxTradeAmount — «obsolete» (не используются). maxLimitOrderValue есть только в примере ответа, в
//! таблице полей нет — не используется (проверить на живом ответе). maxMarketOrderValue «Maximum single market order value.
//! Unit: USDT» — рыночная продажа (решение 662). Точность → шаг 10^−n (документация называет поля
//! precision, шага нет — сверить с живым ордером, урок 2).
//! Минимум суммы пары не к USDT — minOrderAmount «Minimum order amount, in terms of the quote coin» из UTA
//! Get Instruments https://www.bitget.com/docs/catalog/market-market-data/market-instruments (тот же ответ, что
//! classic_list уже читает для класса). Записи 03.12.2026 (35 пар, 31 к USDC): minOrderAmount = minTradeUSDT везде.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::gateway::errors::GatewayResult;

use super::num;
use super::symbols::{
    STATUS_GRAY, STATUS_HALT, STATUS_OFFLINE, STATUS_ONLINE, STATUS_UNKNOWN, SymbolRules,
};

/// Котируемая монета, к которой относится minTradeUSDT («Minimum trading volume (USDT)»).
const USDT: &str = "USDT";
/// Наибольшая точность Decimal (28 знаков).
const MAX_SCALE: u32 = 28;

use super::classic_catalog::{Catalog, Missing};

/// Ключом связи служит symbol биржи. isReality берётся из публичного справочника SPOT
/// (https://www.bitget.com/docs/catalog/market-market-data/market-instruments).
/// https://www.bitget.com/docs/uta/reality-trading-guide описывает отдельную торговлю rToken.
pub(super) fn classic_list(
    data: &Value,
    instruments: &Value,
    quote: &str,
) -> GatewayResult<(Catalog, Vec<String>)> {
    let symbols = data
        .as_array()
        .ok_or_else(|| super::errors::bad("symbols: data не массив", ""))?;
    if !symbols
        .iter()
        .any(|row| row["symbol"].is_string() && row["quoteCoin"].is_string())
    {
        return Err(super::errors::bad(
            "symbols: нет ни одной распознаваемой пары",
            "",
        ));
    }
    let rows = instruments
        .as_array()
        .ok_or_else(|| super::errors::bad("instruments SPOT: data не массив", ""))?;
    let mut classes = HashMap::new();
    let mut ambiguous = HashSet::new();
    let mut min_amount = HashMap::new();
    for row in rows {
        if row["category"] != "SPOT" {
            continue;
        }
        if let Some(symbol) = row["symbol"].as_str().filter(|s| !s.is_empty()) {
            min_amount.insert(symbol, row);
            if row.get("isReality").is_some_and(|v| !v.is_string()) {
                ambiguous.insert(symbol);
            }
            // Даже одинаковый дубль нарушает однозначность ключа; он закрывает только свою пару.
            classes
                .entry(symbol)
                .and_modify(|class| {
                    *class = None;
                    ambiguous.insert(symbol);
                })
                .or_insert(row["isReality"].as_str());
        }
    }
    if !classes
        .values()
        .any(|class| matches!(class, Some("yes" | "no")))
    {
        return Err(super::errors::bad(
            "instruments SPOT: ни у одной пары не подтверждён класс",
            "",
        ));
    }
    let (map, mut skipped) = parse_list(data, quote)?;
    let mut classic = HashMap::new();
    let mut reality_bases = HashSet::new();
    let mut missing_class = HashMap::new();
    for (base, mut rules) in map {
        if rules.quote != USDT {
            match quote_min(min_amount.get(rules.symbol.as_str()).copied()) {
                Ok(min) => rules.min_notional = min,
                Err(e) => {
                    skipped.push(format!("{}: {e}", rules.symbol));
                    continue;
                }
            }
        }
        match classes.get(rules.symbol.as_str()) {
            Some(Some("no")) => {
                classic.insert(base, rules);
            }
            Some(Some("yes")) => {
                reality_bases.insert(base);
            }
            class => {
                skipped.push(format!("{}: класс isReality не подтверждён", rules.symbol));
                let omitted = !ambiguous.contains(rules.symbol.as_str())
                    && matches!(class, None | Some(None));
                missing_class.insert(base, Missing::new(rules, omitted));
            }
        }
    }
    skipped.sort();
    Ok((
        Catalog {
            classic: Arc::new(classic),
            reality: reality_bases,
            missing_class,
        },
        skipped,
    ))
}

/// Минимум суммы в котируемой монете из строки UTA Get Instruments — minOrderAmount
/// (https://www.bitget.com/docs/catalog/market-market-data/market-instruments). Принимает: строку пары или None.
/// Возвращает: минимум; None — строки или поля нет. Ошибка BadResponse — поле не число.
fn quote_min(row: Option<&Value>) -> GatewayResult<Option<Decimal>> {
    match row {
        Some(r) => num::dec_opt(r, "minOrderAmount"),
        None => Ok(None),
    }
}

/// Разбор списка: пары с котируемой монетой quote (ключ — тикер монеты, baseCoin). Пара с неразборчивым полем
/// не валит весь справочник, а попадает в skipped («символ: причина»). Ошибка BadResponse — data не массив.
pub fn parse_list(
    data: &Value,
    quote: &str,
) -> GatewayResult<(HashMap<String, SymbolRules>, Vec<String>)> {
    let list = data
        .as_array()
        .ok_or_else(|| super::errors::bad("symbols: data не массив", ""))?;
    let (mut map, mut skipped) = (HashMap::new(), Vec::new());
    for s in list {
        if num::text_opt(s, "quoteCoin").as_deref() != Some(quote) {
            continue;
        }
        match parse(s) {
            Ok(r) => {
                map.insert(r.base.clone(), r);
            }
            Err(e) => skipped.push(format!(
                "{}: {}",
                num::text_opt(s, "symbol").unwrap_or_default(),
                e.message
            )),
        }
    }
    Ok((map, skipped))
}

/// Разбор одной пары. Возвращает: правила. Ошибка BadResponse — нет обязательного поля или точность не целое.
pub fn parse(s: &Value) -> GatewayResult<SymbolRules> {
    let status = match num::text(s, "status")?.as_str() {
        "online" => STATUS_ONLINE,
        "offline" => STATUS_OFFLINE,
        "gray" => STATUS_GRAY,
        "halt" => STATUS_HALT,
        _ => STATUS_UNKNOWN,
    };
    let quote = num::text(s, "quoteCoin")?;
    let min_notional = if quote == USDT {
        num::dec_opt(s, "minTradeUSDT")?
    } else {
        None
    };
    // Решение 662: предел рыночного ордера — в USDT; у других валют пары и при неразборчивом поле — неизвестен.
    let market_max_notional = s
        .get("maxMarketOrderValue")
        .and_then(num::to_dec)
        .filter(|x| quote == USDT && *x > Decimal::ZERO);
    Ok(SymbolRules {
        symbol: num::text(s, "symbol")?,
        base: num::text(s, "baseCoin")?,
        quote,
        tick_size: step(s, "pricePrecision")?,
        step_size: step(s, "quantityPrecision")?,
        min_notional,
        market_max_notional,
        status,
        buy_ratio: num::dec_opt(s, "buyLimitPriceRatio")?,
        sell_ratio: num::dec_opt(s, "sellLimitPriceRatio")?,
    })
}

/// Точность n (знаков после запятой) → шаг 10^−n. Ошибка BadResponse — не целое или больше 28.
fn step(s: &Value, field: &str) -> GatewayResult<Decimal> {
    let n = num::int(s, field)?;
    let n = u32::try_from(n)
        .ok()
        .filter(|n| *n <= MAX_SCALE)
        .ok_or_else(|| super::errors::bad(&format!("{field} = {n} вне 0…28"), &s.to_string()))?;
    Ok(Decimal::new(1, n))
}

#[cfg(test)]
#[path = "classic_catalog_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "symbols_usdc_tests.rs"]
mod usdc_tests;
