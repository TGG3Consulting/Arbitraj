//! Файл: venues/mexc/price_band.rs
//! Что делает: решение 392 (t180) — ценовой коридор лимитного ордера MEXC сейчас (контракт price_band): правило пары
//! из фильтра PERCENT_PRICE_BY_SIDE (symbols_parse.rs price_band) × последняя цена сделки пары.
//! Дополнение 29.11.2026 (живой случай CREO mexc → bsc_dex 17:35:52 UTC: «коридор цены не прочитан (RateLimited: MEXC
//! /api/v3/ticker/price, 62 из 70)»): задана venue.price_band_max_age_ms [mexc] — последняя цена берётся ОДНИМ запросом
//! без symbol (все пары массивом) и служит всем предпроверкам, пока ответ не старше настройки (gateway/ref_prices.rs:
//! одновременные предпроверки ждут один запрос). Не задана — как раньше: запрос с symbol на каждую предпроверку.
//! Лучшие bid/ask живого стакана опорной ценой не годятся: в документации опорная — «latest trade price», не стакан.
//! Кто вызывает: mod.rs (контракт price_band; ядро — перед покупкой, core/price_band.rs).
//! От чего зависит: symbols.rs (правила пары), rest.rs (публичный GET), num.rs, ctx.rs, gateway/price_band.rs,
//! gateway/ref_prices.rs.
//! Настройки: venue.price_band_max_age_ms [mexc] (необязательна); вес запроса — venue.public_ip_weight_10s: rest.rs
//! public_optional → ip_weight.rs slot_optional (окно пути /api/v3/ticker/price — своё, фона в нём нет; места нет — запрос
//! не уходит, ядро считает без коридора).
//!
//! Официально:
//! - коридор — exchangeInfo, PERCENT_PRICE_BY_SIDE: «lastPrice means using the latest trade price»; покупка «orderPrice
//!   <= lastPrice * (1 + bidMultiplierUp)», продажа «orderPrice >= lastPrice * (1 - askMultiplierDown)»
//!   (https://www.mexc.com/api-docs/spot-v3/market-data-endpoints/exchange-information);
//! - последняя цена — Symbol Price Ticker GET /api/v3/ticker/price, symbol «If the symbol is not sent, all symbols will
//!   be returned in an array», ответ {symbol, price} или массив таких, price — «Last price». Вес: mexc.com — «Weight(IP):
//!   10» одним значением (https://www.mexc.com/api-docs/spot-v3/market-data-endpoints/symbol-price-ticker, сверено
//!   17.11.2026); mexcdevelop.github.io/apidocs/spot_v3_en (исходник mexcdevelop/apidocs, ветка spot_v3_en, 20.11.2025) —
//!   symbol 1, все пары 2. По обоим источникам запрос всех пар стоит не больше двух одиночных; ограничитель считает 10
//!   (строже из двух, ip_weight.rs).
//!
//! Рыночный ордер: правило покупки в документации — «only for LIMIT, IMMEDIATE_OR_CANCEL, FILL_OR_KILL»; про продажу
//! тип ордера не назван — действует ли на рыночную продажу, документация не говорит (docs/TASKS.md, вопрос t180).

use std::collections::HashMap;
use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::PriceBand;
use crate::gateway::ref_prices::RefPrices;

use crate::core::types::Pair;

use super::ctx::Ctx;
use super::symbols::Symbols;
use super::{num, rest};

/// Путь последней цены пары (документация — шапка).
const PATH: &str = "/api/v3/ticker/price";

/// Настройка: срок годности ответа «все пары» (мс).
pub const MAX_AGE: &str = "venue.price_band_max_age_ms";

/// Последние цены всех пар (один адаптер MEXC на процесс).
static ALL: RefPrices = RefPrices::new();

/// Что делает: коридор пары сейчас. Принимает: окружение, справочник пар, пару (тикер монеты на MEXC). Возвращает: None —
/// у пары нет фильтра коридора; Some — границы. Ошибки: BadResponse — пары нет в справочнике, ответ без цены пары;
/// RateLimited — нет места в окне веса; сбои запроса — коды rest.rs.
pub async fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<PriceBand>> {
    let rules = symbols.rules(ctx, &on.ticker, on.cash())?;
    let Some(rule) = rules.price_band else {
        return Ok(None);
    };
    let (last, note) = match ctx.int(MAX_AGE) {
        Ok(ms) => {
            let b = ALL
                .get(Duration::from_millis(ms), || async {
                    // Ревью t180, Н2: вес — в окне веса IP, без пропуска сверх бюджета (места нет — не читается).
                    let v = rest::public_optional(ctx, PATH, vec![]).await?;
                    all_prices(&v)
                })
                .await?;
            let last = b.prices.get(&rules.symbol).copied().ok_or_else(|| {
                super::errors::bad(
                    &format!(
                        "ticker/price: в ответе всех пар нет цены {} больше нуля",
                        rules.symbol
                    ),
                    "",
                )
            })?;
            let note = format!(
                "MEXC {}: lastPrice {} ({PATH}, все пары, ответ {} мс назад)",
                rules.symbol,
                last.normalize(),
                b.age_ms()
            );
            (last, note)
        }
        Err(_) => {
            // Не задана — как раньше: запрос пары на каждую предпроверку.
            let v =
                rest::public_optional(ctx, PATH, vec![("symbol", rules.symbol.clone())]).await?;
            let last = last_price(&v)?;
            let note = format!(
                "MEXC {}: lastPrice {} ({PATH})",
                rules.symbol,
                last.normalize()
            );
            (last, note)
        }
    };
    Ok(Some(rule.at(Some(last), note)))
}

/// Последняя цена из ответа Symbol Price Ticker с symbol (объект {symbol, price}). Ошибка BadResponse — нет поля price,
/// оно не число или не больше нуля.
pub fn last_price(v: &Value) -> GatewayResult<Decimal> {
    let p = num::dec(v, "price")?;
    if p <= Decimal::ZERO {
        return Err(super::errors::bad(
            "ticker/price: цена не больше нуля",
            &v.to_string(),
        ));
    }
    Ok(p)
}

/// Что делает: разбор ответа Symbol Price Ticker без symbol — массив {symbol, price}. Запись без символа, без цены
/// или с ценой не больше нуля пропускается (чужая пара не мешает своей; своей пары нет — ошибка в read).
/// Принимает: ответ. Возвращает: символ → цена. Ошибка BadResponse — ответ не массив.
pub fn all_prices(v: &Value) -> GatewayResult<HashMap<String, Decimal>> {
    let list = v.as_array().ok_or_else(|| {
        let raw: String = v.to_string().chars().take(300).collect();
        super::errors::bad("ticker/price: ответ всех пар не массив", &raw)
    })?;
    let mut out = HashMap::with_capacity(list.len());
    for x in list {
        let Some(sym) = x.get("symbol").and_then(Value::as_str) else {
            continue;
        };
        if let Some(p) = x
            .get("price")
            .and_then(num::to_dec)
            .filter(|p| *p > Decimal::ZERO)
        {
            out.insert(sym.to_string(), p);
        }
    }
    Ok(out)
}
