//! Файл: venues/okx/delist.rs
//! Что делает: делистинги OKX (решение 226, контракт delistings) — два источника:
//! (1) справочник инструментов: спот-пары с котируемой монетой venue.quote_asset, у которых задан expTime (время
//!    снятия пары, если её снимают вручную);
//! (2) анонсы делистинга (delist_ann.rs): «OKX to delist A, B and C spot trading pairs» — монеты из заголовка (или
//!    со страницы), время делистинга каждой пары — со страницы анонса (таблица «DORA/USDT | October 3, 2026, 08:00 -
//!    10:00 UTC»); ядро блокирует за delist.block_hours до него.
//! Сбой анонсов не отменяет справочник — причина идёт в warnings ответа.
//! Кто вызывает: mod.rs (Venue::delistings), tests/delist_sources.rs.
//! От чего зависит: rest.rs, num.rs, errors.rs, ctx.rs, delist_ann.rs, gateway/delist_ann.rs, core/types.
//! Настройки: venue.quote_asset; delist.ann_max_age_h, delist.ann_max_pages (анонсы).
//!
//! Официальная документация: Get instruments GET /api/v5/public/instruments?instType=SPOT (20 запросов / 2 с по IP)
//! https://www.okx.com/docs-v5/en/ — «expTime String Expiry time Applicable to SPOT/MARGIN/FUTURES/SWAP/OPTION. … It
//! is the instrument offline time when there is SPOT/MARGIN/FUTURES/SWAP/ manual offline. Update once change.»
//! upcChg («Upcoming changes»: param tickSz, minSz, maxMktSz; newValue; effTime) про снятие пары не сообщает — не
//! используется. Живой ответ 08.11.2026: 1210 спот-инструментов, все state live, expTime и upcChg пусты у всех.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::core::types::{Cash, DelistItem, Delistings};
use crate::gateway::delist_ann::Other;
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::num;
use super::symbols::Symbols;

/// Источник для человека.
const SOURCE: &str = "OKX GET /api/v5/public/instruments: expTime";

/// Что делает: справочник инструментов (expTime) — к основной валюте и к валютам, нужным ядру (решение 770), — и анонсы делистинга (сверка — по
/// парам к тем же валютам). Возвращает: Delistings по фактам API.
/// Ошибки: связь или ответ OKX у справочника, не задана venue.quote_asset, неверный формат справочника.
pub async fn delistings(ctx: &Ctx, symbols: &Symbols) -> GatewayResult<Delistings> {
    let quote = ctx.quote_asset()?;
    let q = vec![("instType", "SPOT".to_string())];
    let data = super::rest::public(ctx, "/api/v5/public/instruments", q).await?;
    let (mut base, known) = parse(&data, &quote)?;
    let mut others = vec![];
    for (cash, other) in symbols.quote.needed(&quote).iter().skip(1) {
        let (got, map) = parse_in(&data, other, cash)?;
        base.items.extend(got.items);
        others.push(Other { cash: cash.clone(), quote: other.clone(), map });
    }
    let ann = super::delist_ann::items(ctx, &known, &quote, &others).await;
    Ok(crate::gateway::delist_ann::merge(base, ann))
}

/// Что делает: разбор ответа справочника по основной валюте биржи. Возвращает и ошибки: как у parse_in.
pub fn parse(data: &Value, quote: &str) -> GatewayResult<(Delistings, HashMap<String, String>)> {
    parse_in(data, quote, &Cash::Base)
}

/// Что делает: разбор data ответа инструментов. Принимает: data, котируемую монету и её подпись. Возвращает: (пары с expTime >
/// 0, справочник «тикер → символ пары» с котируемой монетой quote — для сверки анонсов). Ошибка BadResponse — data
/// не массив, expTime не число, нет baseCcy/instId.
/// Решение 770: неразборчивая пара к другой валюте пропускается, к основной — ошибка, как раньше.
pub fn parse_in(data: &Value, quote: &str, cash: &Cash) -> GatewayResult<(Delistings, HashMap<String, String>)> {
    let list = data
        .as_array()
        .ok_or_else(|| super::errors::bad("instruments: data не массив", ""))?;
    let (mut items, mut known) = (vec![], HashMap::new());
    for s in list.iter().filter(|s| num::text_opt(s, "quoteCcy").as_deref() == Some(quote)) {
        match row(s, cash) {
            Ok((ticker, symbol, item)) => {
                known.insert(ticker, symbol);
                items.extend(item);
            }
            Err(e) if cash.is_base() => return Err(e),
            Err(_) => {}
        }
    }
    Ok((Delistings::of(items), known))
}

/// Пара справочника: тикер, символ и запись делистинга, если она есть. Ошибка BadResponse — неразборчивое поле.
fn row(s: &Value, cash: &Cash) -> GatewayResult<(String, String, Option<DelistItem>)> {
    let ticker = num::text(s, "baseCcy")?;
    let symbol = num::text(s, "instId")?;
    let Some(raw) = num::text_opt(s, "expTime") else {
        return Ok((ticker, symbol, None));
    };
    let ms: i64 = raw
        .parse()
        .map_err(|_| super::errors::bad("expTime не число", &s.to_string()))?;
    if ms <= 0 {
        return Ok((ticker, symbol, None));
    }
    let at = DateTime::<Utc>::from_timestamp_millis(ms)
        .ok_or_else(|| super::errors::bad("expTime вне диапазона", &s.to_string()))?;
    let item = DelistItem {
        ticker: ticker.clone(),
        symbol: symbol.clone(),
        trading_end: Some(at),
        withdraw_end: None,
        source: SOURCE.into(),
        st: false,
        cash: cash.clone(),
    };
    Ok((ticker, symbol, Some(item)))
}
