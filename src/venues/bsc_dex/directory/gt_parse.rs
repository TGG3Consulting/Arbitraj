//! Файл: venues/bsc_dex/directory/gt_parse.rs
//! Что делает: разбор ответов индексатора GeckoTerminal / CoinGecko on-chain (формат JSON:API): страница пулов
//! монеты (data[] + included[] с токенами и DEX), страница списка DEX сети (data[] + links.next) и текст ошибки
//! (errors[].title). Только разбор — без сети.
//! Кто вызывает: directory/gt_http.rs, directory/refresh.rs, directory/check.rs, tests/bsc_dex_directory.rs.
//! От чего зависит: core/types (IndexerDex), serde, rust_decimal, alloy-primitives.
//! Настройки: нет.
//!
//! Официальное описание — https://docs.coingecko.com/demo/reference/top-pools-contract-address
//! (GET /onchain/networks/{network}/tokens/{token_address}/pools: data[].attributes.address, reserve_in_usd;
//! relationships base_token / quote_token / dex; include=base_token,quote_token,dex — объекты в included[]: address,
//! symbol, name) и https://docs.coingecko.com/demo/reference/endpoint-overview (GET /onchain/networks/{network}/dexes).
//! Сверено с записанными ответами 2026-10-24 (tests/data/indexers_2026-10-24): у пулов V4/Infinity address —
//! PoolId (0x + 64 знака), у V2/V3 — адрес контракта; у списка DEX есть links.next (null на последней странице);
//! у Ekubo — «ядро-PoolId», у Carbon — «контроллер-номер пары» (решение 687 — pool_id, запись Ethereum 26.12.2026);
//! страница за пределами — HTTP 400 {"errors":[{"status":"400","title":"expected :page in 1..2; got 3"}]};
//! у ответа пулов links нет.

use std::collections::HashMap;
use std::str::FromStr;

use alloy_primitives::{Address, B256, U256};
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::core::types::IndexerDex;

/// Пул из ответа индексатора — как он есть, до проверки на своём узле.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct IndexedPool {
    pub dex_id: String,
    /// Адрес пула или PoolId — строкой в нижнем регистре (составной id индексатора приведён к PoolId — pool_id).
    pub pool: String,
    pub base: Address,
    pub quote: Address,
    pub base_symbol: String,
    pub quote_symbol: String,
    pub reserve_usd: Option<Decimal>,
}

#[derive(Deserialize)]
struct Page {
    data: Vec<Item>,
    #[serde(default)]
    included: Vec<Included>,
}

#[derive(Deserialize)]
struct Item {
    attributes: Attrs,
    relationships: Rels,
}

#[derive(Deserialize)]
struct Attrs {
    address: String,
    reserve_in_usd: Option<String>,
}

#[derive(Deserialize)]
struct Rels {
    base_token: Rel,
    quote_token: Rel,
    dex: Rel,
}

#[derive(Deserialize)]
struct Rel {
    data: RelData,
}

#[derive(Deserialize)]
struct RelData {
    id: String,
}

#[derive(Deserialize)]
struct Included {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    attributes: IncAttrs,
}

#[derive(Deserialize)]
struct IncAttrs {
    address: Option<String>,
    symbol: Option<String>,
    name: Option<String>,
}

/// Что делает: id пула индексатора в том виде, в каком его знает бот (решение 687). У пулов общего контракта индексатор
/// пишет «контракт-PoolId» (Ekubo) или «контракт-номер» (Carbon, пара №7 — «0xc537…45e1-7»): берётся PoolId, номер —
/// 32 байта, как carbon::pair_id. Контракт тут не сверяется: пул ищется в ядре / контроллере из настроек DEX, чужой там
/// не найдётся. Прочее — как есть, строчными. Принимает: строку индексатора. Ошибок нет.
pub fn pool_id(raw: &str) -> String {
    let raw = raw.to_lowercase();
    let Some((site, tail)) = raw.split_once('-') else { return raw };
    if Address::from_str(site).is_err() {
        return raw;
    }
    if tail.len() == 66 && B256::from_str(tail).is_ok() {
        return tail.to_string();
    }
    match tail.parse::<u128>() {
        Ok(n) if n > 0 => format!("{}", B256::from(U256::from(n))),
        _ => raw,
    }
}

/// Страница пулов монеты. Принимает: тело ответа. Возвращает: пулы по порядку ответа.
/// Ошибка — текст: тело не по формату, у пула нет токена в included или адрес токена не адрес.
pub fn pools(body: &str) -> Result<Vec<IndexedPool>, String> {
    let page: Page = serde_json::from_str(body).map_err(|e| format!("не по формату: {e}"))?;
    let tokens: HashMap<&str, &IncAttrs> = page
        .included
        .iter()
        .filter(|i| i.kind == "token")
        .map(|i| (i.id.as_str(), &i.attributes))
        .collect();
    let token = |id: &str| -> Result<(Address, String), String> {
        let t = tokens
            .get(id)
            .ok_or_else(|| format!("токена {id} нет в included"))?;
        let a = t.address.as_deref().unwrap_or_default();
        let addr = Address::from_str(a).map_err(|_| format!("токен {id}: «{a}» — не адрес"))?;
        Ok((addr, t.symbol.clone().unwrap_or_default()))
    };
    let mut out = Vec::with_capacity(page.data.len());
    for item in page.data {
        let (base, base_symbol) = token(&item.relationships.base_token.data.id)?;
        let (quote, quote_symbol) = token(&item.relationships.quote_token.data.id)?;
        let reserve = item.attributes.reserve_in_usd.as_deref();
        out.push(IndexedPool {
            dex_id: item.relationships.dex.data.id,
            pool: pool_id(&item.attributes.address),
            base,
            quote,
            base_symbol,
            quote_symbol,
            reserve_usd: reserve.and_then(|r| Decimal::from_str(r).ok()),
        });
    }
    Ok(out)
}

#[derive(Deserialize)]
struct DexPage {
    data: Vec<DexItem>,
    links: Option<Links>,
}

#[derive(Deserialize)]
struct DexItem {
    id: String,
    attributes: IncAttrs,
}

#[derive(Deserialize)]
struct Links {
    next: Option<String>,
}

/// Страница списка DEX сети. Принимает: тело. Возвращает: (DEX страницы, есть ли следующая — links.next не null).
/// Ошибка — текст: тело не по формату.
pub fn dexes(body: &str) -> Result<(Vec<IndexerDex>, bool), String> {
    let page: DexPage = serde_json::from_str(body).map_err(|e| format!("не по формату: {e}"))?;
    let list = page
        .data
        .into_iter()
        .map(|d| IndexerDex {
            name: d.attributes.name.unwrap_or_else(|| d.id.clone()),
            id: d.id,
        })
        .collect();
    let next = page.links.and_then(|l| l.next).is_some();
    Ok((list, next))
}

#[derive(Deserialize)]
struct Errors {
    errors: Vec<ErrorItem>,
}

#[derive(Deserialize)]
struct ErrorItem {
    title: Option<String>,
}

/// Текст ошибки индексатора (errors[].title через «; »). None — тело не в формате ошибки. Ошибок нет.
pub fn error_title(body: &str) -> Option<String> {
    let e: Errors = serde_json::from_str(body).ok()?;
    let list: Vec<String> = e.errors.into_iter().filter_map(|i| i.title).collect();
    (!list.is_empty()).then(|| list.join("; "))
}

/// Причина HTTP 429 для интерфейса. Снаружи приходят управляющие строки, URL и прочие
/// произвольные данные. В итог попадают только числовые поля кода/лимита и известный смысл.
pub(super) fn quota_detail(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let status = value.get("status");
    let code = status
        .and_then(|s| s.get("error_code"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let titles = value["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["title"].as_str());
    let messages = [
        value["status"]["error_message"].as_str(),
        value["error"].as_str(),
    ];
    let reason = messages
        .into_iter()
        .flatten()
        .chain(titles)
        .find_map(quota_reason);
    match (code, reason) {
        (Some(c), Some(why)) => Some(format!("код поставщика {c}, {why}")),
        (Some(c), None) => Some(format!("код поставщика {c}, тип лимита не указан")),
        (None, why) => why,
    }
}

/// settle-base-discovery п. 1: ответ — «исчерпан счёт вызовов» (то же пояснение, что даёт «исчерпан лимит N вызовов»
/// в quota_detail: status.error_message, error или errors[].title вида «You've reached N calls limit»). Принимает: тело
/// ответа. Возвращает: true — счёт исчерпан; иначе (отказ по частоте, неопознанное тело) — false. Ошибок нет.
pub fn calls_limit(body: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    let titles = value["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["title"].as_str());
    [
        value["status"]["error_message"].as_str(),
        value["error"].as_str(),
    ]
    .into_iter()
    .flatten()
    .chain(titles)
    .any(|t| calls_count(t).is_some())
}

/// Число из «You've reached N calls limit…» (с разделителем тысяч). Ошибок нет.
fn calls_count(text: &str) -> Option<u32> {
    text.trim()
        .strip_prefix("You've reached ")
        .and_then(|tail| tail.split_once(" calls limit"))
        .and_then(|(count, _)| count.replace(',', "").parse::<u32>().ok())
}

fn quota_reason(text: &str) -> Option<String> {
    let text = text.trim();
    if let Some(n) = calls_count(text) {
        return Some(format!("исчерпан лимит {n} вызовов"));
    }
    let first = text.split('.').next()?.trim();
    ["You've exceeded the Rate Limit", "Rate limit exceeded"]
        .iter()
        .any(|title| first.eq_ignore_ascii_case(title))
        .then(|| "поставщик сообщил об ограничении частоты запросов".to_owned())
}
