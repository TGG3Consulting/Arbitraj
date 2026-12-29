//! Файл: venues/gate/delist.rs
//! Что делает: делистинги Gate (решение 175, контракт delistings) — пары с котируемой монетой venue.quote_asset, у
//! которых в справочнике пар задано время делистинга.
//! Кто вызывает: mod.rs (Venue::delistings), tests/delist_parse.rs.
//! От чего зависит: rest.rs, num.rs, errors.rs, ctx.rs, core/types (Delistings).
//! Настройки: venue.quote_asset.
//!
//! Официальная документация: API v4 → Spot → «Query all supported currency pairs» (GET /spot/currency_pairs)
//! https://www.gate.com/docs/developers/apiv4/en/ ; модель CurrencyPair (SDK
//! https://github.com/gate/gateapi-python/blob/master/docs/CurrencyPair.md): delisting_time — «Expected delisting time
//! as a Unix timestamp in seconds», base, quote, id. Времени закрытия вывода в модели нет. Поле отсутствует или 0 —
//! делистинга нет (в записанном ответе 2026-11-04 у 2154 пар из 2188 поля нет, у 34 — время в будущем).

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::core::types::{Cash, DelistItem, Delistings};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::num;
use super::symbols::Symbols;

/// Источник для человека.
const SOURCE: &str = "Gate GET /spot/currency_pairs: delisting_time";

/// Что делает: запрашивает справочник пар и выбирает пары в делистинге — к основной валюте и к валютам, нужным ядру (решение 770).
/// Возвращает: Delistings по фактам API.
/// Ошибки: связь, ответ Gate, не задана venue.quote_asset, неверный формат.
pub async fn delistings(ctx: &Ctx, symbols: &Symbols) -> GatewayResult<Delistings> {
    let quotes = symbols.quote.needed(&ctx.quote_asset()?);
    let info = super::rest::public_heavy(ctx, "/spot/currency_pairs", vec![]).await?;
    let mut all = vec![];
    for (cash, quote) in &quotes {
        all.extend(parse_in(&info, quote, cash)?.items);
    }
    Ok(Delistings::of(all))
}

/// Что делает: разбор ответа GET /spot/currency_pairs по основной валюте биржи. Ошибки: как у parse_in.
pub fn parse(data: &Value, quote: &str) -> GatewayResult<Delistings> {
    parse_in(data, quote, &Cash::Base)
}

/// Что делает: разбор ответа GET /spot/currency_pairs. Принимает: ответ, котируемую монету и её подпись. Возвращает: пары с
/// котируемой монетой quote и delisting_time > 0. Ошибка BadResponse — ответ не массив, неверное время у пары к основной валюте;
/// неразборчивая пара к другой пропускается.
pub fn parse_in(data: &Value, quote: &str, cash: &Cash) -> GatewayResult<Delistings> {
    let list = data
        .as_array()
        .ok_or_else(|| super::errors::bad("currency_pairs не массив", &data.to_string()))?;
    let mut items = vec![];
    for s in list.iter().filter(|s| num::text_opt(s, "quote").as_deref() == Some(quote)) {
        match item(s, cash) {
            Ok(x) => items.extend(x),
            Err(e) if cash.is_base() => return Err(e),
            Err(_) => {}
        }
    }
    Ok(Delistings::of(items))
}

/// Делистинг одной пары. None — времени снятия нет. Ошибка BadResponse — время не число или вне диапазона, нет base / id.
fn item(s: &Value, cash: &Cash) -> GatewayResult<Option<DelistItem>> {
    let Some(raw) = num::text_opt(s, "delisting_time") else {
        return Ok(None);
    };
    let secs: i64 = raw
        .parse()
        .map_err(|_| super::errors::bad("delisting_time не число", &s.to_string()))?;
    if secs <= 0 {
        return Ok(None);
    }
    let at = DateTime::<Utc>::from_timestamp(secs, 0)
        .ok_or_else(|| super::errors::bad("delisting_time вне диапазона", &s.to_string()))?;
    Ok(Some(DelistItem {
        ticker: num::text(s, "base")?,
        symbol: num::text(s, "id")?,
        trading_end: Some(at),
        withdraw_end: None,
        source: SOURCE.into(),
        st: false,
        cash: cash.clone(),
    }))
}
