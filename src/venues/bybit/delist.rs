//! Файл: venues/bybit/delist.rs
//! Что делает: делистинги Bybit (решение 226, контракт delistings) — два источника:
//! (1) справочник спот-пар: пары с котируемой монетой venue.quote_asset и меткой stTag = "1" (special treatment) —
//!    запись с признаком st (блок только при delist.st_block Bybit = да, уточнение Тиграна 08.11.2026);
//! (2) анонсы делистинга (delist_ann.rs): «Delisting of A, B and C», «Bybit to Delist N Token(s) on …» — монеты из
//!    заголовка или со страницы анонса и время делистинга — ядро блокирует за delist.block_hours до него.
//! Сбой анонсов не отменяет справочник — причина идёт в warnings ответа.
//! Кто вызывает: mod.rs (Venue::delistings), tests/delist_sources.rs.
//! От чего зависит: rest.rs, num.rs, errors.rs, ctx.rs, delist_ann.rs, gateway/delist_ann.rs, core/types.
//! Настройки: venue.quote_asset; delist.ann_max_age_h, delist.ann_max_pages (анонсы).
//!
//! Официальная документация: Get Instruments Info GET /v5/market/instruments-info?category=spot
//! https://bybit-exchange.github.io/docs/v5/market/instrument — «stTag string Whether or not it has an special
//! treatment label. 0: false, 1: true»; status у спота — только Trading (времени делистинга нет). Метка — у ПАРЫ:
//! живой ответ 08.11.2026 — 521 пара, stTag "1" у 13 (FTTUSDT, CTCUSDT, …), при этом DYDXUSDC "1", а DYDXUSDT "0";
//! поэтому берутся только пары с venue.quote_asset.

use std::collections::HashMap;

use serde_json::Value;

use crate::core::types::{Cash, DelistItem, Delistings};
use crate::gateway::delist_ann::Other;
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::num;
use super::symbols::Symbols;

/// Источник для человека.
const SOURCE: &str =
    "Bybit GET /v5/market/instruments-info (spot): stTag = 1 (special treatment — риск делистинга)";

/// Что делает: справочник спот-пар (stTag) — к основной валюте и к валютам, нужным ядру (решение 770), — и анонсы делистинга (сверка — по
/// парам к тем же валютам). Возвращает: Delistings по фактам API.
/// Ошибки: связь или ответ Bybit у справочника, не задана venue.quote_asset, неверный формат справочника.
pub async fn delistings(ctx: &Ctx, symbols: &Symbols) -> GatewayResult<Delistings> {
    let quote = ctx.quote_asset()?;
    let p = vec![("category", "spot".to_string())];
    let info = super::rest::public(ctx, "/v5/market/instruments-info", p).await?;
    let (mut base, known) = parse(&info, &quote)?;
    let mut others = vec![];
    for (cash, other) in symbols.quote.needed(&quote).iter().skip(1) {
        let (got, map) = parse_in(&info, other, cash)?;
        base.items.extend(got.items);
        others.push(Other { cash: cash.clone(), quote: other.clone(), map });
    }
    let ann = super::delist_ann::items(ctx, &known, &quote, &others).await;
    Ok(crate::gateway::delist_ann::merge(base, ann))
}

/// Что делает: разбор ответа справочника по основной валюте биржи. Возвращает и ошибки: как у parse_in.
pub fn parse(info: &Value, quote: &str) -> GatewayResult<(Delistings, HashMap<String, String>)> {
    parse_in(info, quote, &Cash::Base)
}

/// Что делает: разбор result ответа. Принимает: result ({list: [...]}), котируемую монету и её подпись. Возвращает: (пары со
/// stTag "1", справочник «тикер → символ» с котируемой монетой quote — для сверки анонсов). Ошибка BadResponse — нет
/// list, нет baseCoin/symbol.
/// Решение 770: неразборчивая пара к другой валюте пропускается, к основной — ошибка, как раньше.
pub fn parse_in(info: &Value, quote: &str, cash: &Cash) -> GatewayResult<(Delistings, HashMap<String, String>)> {
    let list = info
        .get("list")
        .and_then(Value::as_array)
        .ok_or_else(|| super::errors::bad("instruments-info: нет list", ""))?;
    let (mut items, mut known) = (vec![], HashMap::new());
    for s in list.iter().filter(|s| num::text_opt(s, "quoteCoin").as_deref() == Some(quote)) {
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
    let ticker = num::text(s, "baseCoin")?;
    let symbol = num::text(s, "symbol")?;
    if num::text_opt(s, "stTag").as_deref() != Some("1") {
        return Ok((ticker, symbol, None));
    }
    let item = DelistItem {
        ticker: ticker.clone(),
        symbol: symbol.clone(),
        trading_end: None,
        withdraw_end: None,
        source: SOURCE.into(),
        st: true,
        cash: cash.clone(),
    };
    Ok((ticker, symbol, Some(item)))
}
