//! Файл: venues/bingx/all_balances_parse.rs
//! Что делает: чистый разбор ответов BingX о балансах счетов (решение 144) — JSON (поле data ответа) → строки
//! и сведения счёта. Сети и настроек нет: только Value → данные, чтобы разбор проверялся на записанных ответах.
//! Кто вызывает: all_balances.rs.
//! От чего зависит: num.rs, core/types (Balance).
//! Настройки: нет.
//!
//! Официальная документация (BingX api-ai-skills — официальные справочники BingX, и docs-v3):
//! - Спот: `GET /openApi/spot/v1/account/balance`, data.balances[] {asset, free, locked}.
//! - Фонд: `GET /openApi/fund/v1/account/balance`, живой ответ BingX 04.12.2026 содержит data.assets[]
//!   с теми же полями, но числовыми free/locked. Справочник описывает этот путь отдельно от spot:
//!   https://github.com/BingX-API/api-ai-skills/blob/main/skills/spot-account/api-reference.md#2-query-fund-account-balance
//! - Фьючерсы USDT-M: data[] {asset, balance, equity, unrealizedProfit, realisedProfit, availableMargin, usedMargin,
//!   freezedMargin} — https://github.com/BingX-API/api-ai-skills/blob/main/skills/swap-account/api-reference.md
//!   (docs-v3: Swap → Account Endpoints → Query account data).
//! - Фьючерсы COIN-M: data[] {asset, balance, equity, unrealizedProfit, availableMargin, usedMargin, freezedMargin} —
//!   https://github.com/BingX-API/api-ai-skills/blob/main/skills/cswap-trade/api-reference.md (docs-v3: Coin-M Futures
//!   → Query Account Assets).
//! - Стандартные фьючерсы: {asset, balance, crossWalletBalance, crossUnPnl, availableBalance, …} —
//!   https://github.com/BingX-API/api-ai-skills/blob/main/skills/standard-trade/api-reference.md («Query Standard
//!   Contract Balance»); массив это или объект — в документации не сказано, принимаются оба.
//! - Обзор всех счетов: {accountType, usdtBalance}; в api-ai-skills data — массив, в примере docs-v3 —
//!   {result:[…], pageId, total}: принимаются оба —
//!   https://github.com/BingX-API/api-ai-skills/blob/main/skills/fund-account/api-reference.md («Asset Overview»).

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Balance, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::{errors, num};

/// Строки фонда с подтверждённой формой ответа BingX; неизвестная форма — ошибка, а не нулевой баланс.
pub fn funding_balances(venue: &VenueId, data: &Value) -> GatewayResult<Vec<Balance>> {
    let field = match (data.get("assets"), data.get("balances")) {
        (Some(_), None) => "assets",
        (None, Some(Value::Null)) => return Ok(Vec::new()),
        (None, Some(_)) => "balances",
        _ => {
            return Err(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                "BingX: неизвестная форма баланса Funding",
            ));
        }
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in num::arr(data, field)? {
        let item = balance_row(venue, row)?;
        if item.free < Decimal::ZERO
            || item.locked < Decimal::ZERO
            || !seen.insert(item.asset.to_ascii_uppercase())
        {
            return Err(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                "BingX: отрицательный или повторяющийся баланс Funding",
            ));
        }
        if !item.free.is_zero() || !item.locked.is_zero() {
            out.push(item);
        }
    }
    Ok(out)
}

pub(crate) fn spot_balances(venue: &VenueId, data: &Value) -> GatewayResult<Vec<Balance>> {
    num::arr(data, "balances")?
        .iter()
        .map(|row| balance_row(venue, row))
        .collect()
}

fn balance_row(venue: &VenueId, row: &Value) -> GatewayResult<Balance> {
    Ok(Balance {
        venue: venue.clone(),
        asset: num::text(row, "asset")?,
        free: num::dec(row, "free")?,
        locked: num::dec(row, "locked")?,
    })
}

/// Что делает: строки фьючерсного счёта USDT-M или COIN-M: free — availableMargin, locked — usedMargin + freezedMargin
/// (поля документации, без своих формул). Сведения — по каждой монете с ненулевым balance или equity: balance,
/// equity, unrealizedProfit и, если есть, realisedProfit.
/// Принимает: площадку, data ответа (массив). Возвращает: (строки, сведения или None).
/// Ошибки: BadResponse — не массив или поля не числа.
pub fn margin(venue: &VenueId, data: &Value) -> GatewayResult<(Vec<Balance>, Option<String>)> {
    let mut rows = Vec::new();
    let mut notes = Vec::new();
    for a in list(data)? {
        let asset = num::text(a, "asset")?;
        let used = num::dec_opt(a, "usedMargin")?.unwrap_or_default();
        let frozen = num::dec_opt(a, "freezedMargin")?.unwrap_or_default();
        push(
            &mut rows,
            venue,
            asset.clone(),
            num::dec(a, "availableMargin")?,
            used + frozen,
        );
        let balance = num::dec(a, "balance")?;
        let equity = num::dec(a, "equity")?;
        if balance.is_zero() && equity.is_zero() {
            continue;
        }
        let mut n = format!(
            "{asset}: баланс {}, эквити {}, нереализованный PnL {}",
            balance.normalize(),
            equity.normalize(),
            num::dec(a, "unrealizedProfit")?.normalize()
        );
        if let Some(r) = num::dec_opt(a, "realisedProfit")? {
            n.push_str(&format!(", реализованный PnL {}", r.normalize()));
        }
        notes.push(n);
    }
    Ok((rows, joined(notes)))
}

/// Что делает: строки стандартных фьючерсов: free — availableBalance, locked — 0 (поля «в марже» в документации нет).
/// Сведения — balance, crossWalletBalance, crossUnPnl по монетам с ненулевым balance.
/// Принимает: площадку, data ответа (массив или объект). Возвращает: (строки, сведения или None).
/// Ошибки: BadResponse — поля не числа.
pub fn standard(venue: &VenueId, data: &Value) -> GatewayResult<(Vec<Balance>, Option<String>)> {
    let mut rows = Vec::new();
    let mut notes = Vec::new();
    for a in list(data)? {
        let asset = num::text(a, "asset")?;
        let balance = num::dec(a, "balance")?;
        push(
            &mut rows,
            venue,
            asset.clone(),
            num::dec(a, "availableBalance")?,
            Decimal::ZERO,
        );
        if !balance.is_zero() {
            notes.push(format!(
                "{asset}: всего {}, кросс-кошелёк {}, нереализованный PnL {}",
                balance.normalize(),
                num::dec_opt(a, "crossWalletBalance")?
                    .unwrap_or_default()
                    .normalize(),
                num::dec_opt(a, "crossUnPnl")?
                    .unwrap_or_default()
                    .normalize()
            ));
        }
    }
    Ok((rows, joined(notes)))
}

/// Что делает: обзор всех счетов — пары (accountType, usdtBalance) как прислал BingX.
/// Принимает: data ответа (массив или {result:[…]}). Возвращает: список пар.
/// Ошибки: BadResponse — нет массива, поля accountType или usdtBalance не число.
pub fn overview(data: &Value) -> GatewayResult<Vec<(String, Decimal)>> {
    let rows = match data.get("result") {
        Some(r) => r,
        None => data,
    };
    list(rows)?
        .iter()
        .map(|r| Ok((num::text(r, "accountType")?, num::dec(r, "usdtBalance")?)))
        .collect()
}

/// Что делает: название счёта по-русски для accountType обзора (значения — из документации «Asset Overview»).
/// Принимает: accountType. Возвращает: название; неизвестный тип — как прислал BingX. Ошибок нет.
pub fn overview_name(kind: &str) -> String {
    match kind {
        "sopt" => "Спот / Фонд (sopt)".into(),
        "stdFutures" => "Стандартные фьючерсы".into(),
        "coinMPerp" => "Фьючерсы COIN-M".into(),
        "USDTMPerp" => "Фьючерсы USDT-M".into(),
        "copyTrading" => "Копитрейдинг".into(),
        "grid" => "Сеточные стратегии (grid)".into(),
        "eran" => "Earn (сбережения)".into(),
        "c2c" => "C2C".into(),
        other => format!("Счёт BingX «{other}»"),
    }
}

/// Массив: сам data, если массив; объект — один элемент. Ошибка BadResponse — иное.
fn list(data: &Value) -> GatewayResult<Vec<&Value>> {
    match data {
        Value::Array(a) => Ok(a.iter().collect()),
        Value::Object(_) => Ok(vec![data]),
        other => Err(errors::bad("ожидался массив счетов", &other.to_string())),
    }
}

/// Добавляет строку, если она не нулевая.
fn push(out: &mut Vec<Balance>, venue: &VenueId, asset: String, free: Decimal, locked: Decimal) {
    if free.is_zero() && locked.is_zero() {
        return;
    }
    out.push(Balance {
        venue: venue.clone(),
        asset,
        free: free.normalize(),
        locked: locked.normalize(),
    });
}

/// Сведения через «; », пусто — None.
fn joined(notes: Vec<String>) -> Option<String> {
    (!notes.is_empty()).then(|| notes.join("; "))
}

#[cfg(test)]
mod balance_fixtures {
    use super::*;
    use serde_json::json;

    #[test]
    fn cat_funding_assets_from_bingx_response_are_exact_and_locked_is_separate() {
        let raw = include_str!("../../../tests/data/bingx/cat_funding_data_2026-12-04.json");
        let data = serde_json::from_str(raw).unwrap();
        let rows = funding_balances(&VenueId("bingx".into()), &data).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].asset, "CAT");
        assert_eq!(rows[0].free, Decimal::new(788027, 8));
        assert_eq!(rows[0].locked, Decimal::ZERO);
        assert_eq!(rows[1].asset, "EVAA");
        assert_eq!(rows[1].free, Decimal::ZERO);
        assert_eq!(rows[1].locked, Decimal::new(66863069998, 8));
    }

    #[test]
    fn cat_spot_uses_the_observed_free_and_locked_balances() {
        let raw = include_str!("../../../tests/data/bingx/cat_spot_data_2026-12-04.json");
        let data = serde_json::from_str(raw).unwrap();
        let rows = spot_balances(&VenueId("bingx".into()), &data).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].asset, "CAT");
        assert_eq!(rows[0].free, Decimal::new(906027, 8));
        assert_eq!(rows[0].locked, Decimal::ZERO);
    }

    #[test]
    fn funding_accepts_legacy_and_explicit_empty_but_fails_closed_on_ambiguity() {
        let venue = VenueId("bingx".into());
        let empty = serde_json::from_str(include_str!(
            "../../../tests/data/bingx/cat_funding_empty_live.json"
        ))
        .unwrap();
        for data in [empty, json!({"balances":null})] {
            assert!(funding_balances(&venue, &data).unwrap().is_empty());
        }
        let row = json!({"asset":"CAT","free":"0.1","locked":"0.2"});
        let data = json!({"balances":[row.clone()]});
        let result = funding_balances(&venue, &data).unwrap();
        assert_eq!(result[0].free, Decimal::new(1, 1));
        assert_eq!(result[0].locked, Decimal::new(2, 1));
        for bad in [
            json!({}),
            json!({"assets":null}),
            json!({"assets":[],"balances":[]}),
            json!({"assets":[{"asset":"CAT","free":"1"}]}),
            json!({"assets":[{"asset":"CAT","free":"-1","locked":"0"}]}),
            json!({"assets":[row.clone(),row.clone()]}),
        ] {
            assert_eq!(
                funding_balances(&venue, &bad).unwrap_err().code,
                ErrorCode::BadResponse
            );
        }
    }
}
