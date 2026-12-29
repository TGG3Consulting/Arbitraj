//! Файл: venues/xt/symbols_parse.rs
//! Что делает: разбор ответа /v4/public/symbol XT.com в правила пар (SymbolRules): состояние, торговля через API,
//! фильтры PRICE / QUANTITY / QUOTE_QTY, точности, ставка тейкера пары, типы ордера и сроки действия.
//! Кто вызывает: symbols.rs (refresh, в spawn_blocking), tests/xt_real_data.rs.
//! От чего зависит: num.rs, errors.rs, ctx.rs (тикер), symbols.rs (SymbolRules, коды состояния).
//! Настройки: нет.
//!
//! Официально (https://doc.xt.com/docs/spot/Market/GetSymbolInformation, `_market/2symbol.md`): result {time, version, symbols[]}; пара:
//! symbol («btc_usdt»), state (ONLINE, OFFLINE, DELISTED), tradingEnabled, openapiEnabled («Openapi transaction is
//! available or not»), baseCurrency, quoteCurrency, pricePrecision, quantityPrecision, takerFeeRate, makerFeeRate,
//! orderTypes, timeInForces, filters[{filter: PRICE|QUANTITY (min, max, tickSize) | QUOTE_QTY (min) |
//! PROTECTION_LIMIT | PROTECTION_MARKET | PROTECTION_ONLINE}]. «Each of the above items can be null, when it is null,
//! it means that this item is no longer restricted». Шаг — от минимума: «price must be equal to minPrice+(integer
//! multiple of tickSize)», то же у количества. PROTECTION_LIMIT считается от последней цены сделки — её в справочнике нет:
//! правилами ордера не проверяется; решение 392 (t180) — правило коридора пары разбирается (price_band, данные), но ядру
//! не отдаётся (ревью Б3: опорная цена не подтверждена документацией); отказ ORDER_F05xx — как раньше (отчёт 167).
//! Решение 190: верхний предел (max) больше, чем помещается в Decimal (~7.9·10^28), — «без ограничения», как null по
//! документации. Живой ответ 06.11.2026: pepe_usdt QUANTITY max = "1000000000000000000000000000000" (10^30) ронял
//! разбор ВСЕГО справочника — подписка XT не поднималась (tests/data/xt_live_2026-11-06).

use std::collections::HashMap;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Cash;
use crate::gateway::by_pair::ByPair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::PriceBandRule;

use super::ctx::ticker;
use super::num;
use super::symbols::{Range, SymbolRules, state_code};

/// Разобранный справочник: версия ответа и пары с котируемой монетой (ключ — тикер ядра).
pub struct Parsed {
    /// version ответа (при той же версии XT список не присылает).
    pub version: Option<String>,
    /// None — список не прислан (версия не изменилась).
    pub map: Option<HashMap<String, SymbolRules>>,
}

/// Разобранный справочник нескольких валют: версия, пары, пропущенные.
pub type All = (Option<String>, Option<ByPair<SymbolRules>>, Vec<String>);

/// Что делает: разбор result /v4/public/symbol. Принимает: result, котируемую монету (venue.quote_asset, регистр не
/// важен). Возвращает: Parsed. Ошибка BadResponse — у пары нет обязательных полей или фильтр не число.
pub fn parse_list(data: &Value, quote: &str) -> GatewayResult<Parsed> {
    let version = num::text_opt(data, "version");
    let Some(list) = data.get("symbols").and_then(Value::as_array) else {
        return Ok(Parsed { version, map: None });
    };
    let mut map = HashMap::new();
    for s in list {
        let q = num::text_opt(s, "quoteCurrency").unwrap_or_default();
        if !q.eq_ignore_ascii_case(quote) {
            continue;
        }
        let r = parse(s)?;
        map.insert(r.ticker.clone(), r);
    }
    Ok(Parsed {
        version,
        map: Some(map),
    })
}

/// То же по нескольким валютам (решение 770). Принимает: result, валюты (подпись, тикер; основная — первой). Возвращает: версию, пары по
/// монете и валюте (None — список не прислан), пропущенные «символ: причина». Неразборчивая пара к другой валюте пропускается, к
/// основной — ошибка BadResponse, как у parse_list.
pub fn parse_all(data: &Value, quotes: &[(Cash, String)]) -> GatewayResult<All> {
    let (mut version, mut map, mut skipped) = (None, None, vec![]);
    for (cash, quote) in quotes {
        if cash.is_base() {
            let p = parse_list(data, quote)?;
            version = p.version;
            map = p.map.map(ByPair::from);
            continue;
        }
        let (Some(all), Some(list)) = (map.as_mut(), data.get("symbols").and_then(Value::as_array)) else {
            continue;
        };
        let own = |s: &&Value| num::text_opt(s, "quoteCurrency").is_some_and(|q| q.eq_ignore_ascii_case(quote));
        for s in list.iter().filter(own) {
            match parse(s) {
                Ok(r) => all.insert(&r.ticker.clone(), cash, r),
                Err(e) => skipped.push(format!("{}: {}", num::text_opt(s, "symbol").unwrap_or_default(), e.message)),
            }
        }
    }
    Ok((version, map, skipped))
}

/// Разбор одной пары. Ошибка BadResponse — нет symbol/state/baseCurrency или поле не число.
fn parse(s: &Value) -> GatewayResult<SymbolRules> {
    let symbol = num::text(s, "symbol")?;
    let state_text = num::text(s, "state")?;
    let flag = |f: &str| matches!(s.get(f), Some(Value::Bool(true)));
    let api = flag("tradingEnabled") && flag("openapiEnabled");
    let precision = |f: &str| num::text_opt(s, f).and_then(|p| p.parse::<u32>().ok());
    let list = |f: &str| {
        s.get(f).and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
    };
    let quote_min = match filter(s, "QUOTE_QTY") {
        Some(f) => num::dec_opt(f, "min")?,
        None => None,
    };
    Ok(SymbolRules {
        ticker: ticker(&num::text(s, "baseCurrency")?),
        price: range(filter(s, "PRICE"), precision("pricePrecision"))?,
        qty: range(filter(s, "QUANTITY"), precision("quantityPrecision"))?,
        quote_min,
        taker_fee: num::dec_opt(s, "takerFeeRate")?,
        status: state_code(&state_text),
        state_text,
        trading_enabled: flag("tradingEnabled"),
        openapi_enabled: flag("openapiEnabled"),
        api_buy: api,
        api_sell: api,
        order_types: list("orderTypes"),
        time_in_forces: list("timeInForces"),
        price_band: price_band(filter(s, "PROTECTION_LIMIT"))?,
        symbol,
    })
}

/// Что делает: решение 392 (t180) — ценовой коридор лимитного ордера из фильтра PROTECTION_LIMIT. Официально
/// (https://doc.xt.com/docs/spot/Market/GetSymbolInformation, `_market/2symbol.md`): «There are price protection
/// restrictions for orders whose order type (orderType) is LIMIT»; «buy order: price >= latestPrice-latestPrice*
/// buyMaxDeviation && price <= latestPrice+latestPrice*buyPriceLimitCoefficient»; «sell order: price <= latestPrice+
/// latestPrice*sellMaxDeviation && price >= latestPrice-latestPrice*sellPriceLimitCoefficient»; «If there is no latest
/// transaction price, there will be no restrictions, or if the above parameters are null, the corresponding direction
/// type orders will not be restricted». Живая запись 06.11.2026 (tests/data/xt_live_2026-11-06/symbol_pepe.json):
/// pepe_usdt и btc_usdt — sellPriceLimitCoefficient "0.8", buyMaxDeviation "0.8", buyPriceLimitCoefficient "4",
/// sellMaxDeviation "4". Принимает: фильтр (None — нет). Возвращает: правило; None — фильтра нет или все поля null.
/// Ошибка BadResponse — поле не число.
pub fn price_band(f: Option<&Value>) -> GatewayResult<Option<PriceBandRule>> {
    let Some(f) = f else { return Ok(None) };
    let up = |n: &str| num::dec_opt(f, n).map(|v| v.map(|m| Decimal::ONE + m));
    let down = |n: &str| num::dec_opt(f, n).map(|v| v.map(|m| Decimal::ONE - m));
    let rule = PriceBandRule {
        buy_up: up("buyPriceLimitCoefficient")?,
        buy_down: down("buyMaxDeviation")?,
        sell_up: up("sellMaxDeviation")?,
        sell_down: down("sellPriceLimitCoefficient")?,
        reference: "последняя цена сделки (latestPrice; GET /v4/public/ticker/price, поле p)"
            .into(),
        ..PriceBandRule::default()
    };
    Ok((!rule.is_empty()).then_some(rule))
}

/// Фильтр PRICE или QUANTITY в пределы и шаг; null — без ограничения. Ошибка BadResponse — поле не число.
fn range(f: Option<&Value>, precision: Option<u32>) -> GatewayResult<Range> {
    let get = |n: &str| match f {
        Some(f) => num::dec_opt(f, n),
        None => Ok(None),
    };
    Ok(Range {
        min: get("min")?,
        max: match f {
            Some(f) => max_or_unbounded(f)?,
            None => None,
        },
        tick: get("tickSize")?.filter(|t| *t > Decimal::ZERO),
        precision,
    })
}

/// Верхний предел фильтра (решение 190): целое больше предела Decimal — без ограничения (None), как null по
/// документации. Ошибка BadResponse — поле не число (в т.ч. дробь или знак, не помещающиеся в Decimal).
fn max_or_unbounded(f: &Value) -> GatewayResult<Option<rust_decimal::Decimal>> {
    match num::dec_opt(f, "max") {
        Ok(v) => Ok(v),
        Err(e) => {
            let raw = num::text_opt(f, "max").unwrap_or_default();
            let digits = raw.trim();
            if !digits.is_empty() && digits.len() > 28 && digits.bytes().all(|b| b.is_ascii_digit())
            {
                Ok(None)
            } else {
                Err(e)
            }
        }
    }
}

/// Фильтр пары по полю filter. None — фильтра нет. Ошибок нет.
fn filter<'a>(s: &'a Value, kind: &str) -> Option<&'a Value> {
    s.get("filters")?
        .as_array()?
        .iter()
        .find(|f| f.get("filter").and_then(Value::as_str) == Some(kind))
}
