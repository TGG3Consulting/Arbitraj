//! Файл: venues/poloniex/deposits.rs
//! Что делает: статус депозита Poloniex по хешу транзакции: записи депозитов в окне venue.history_window_s
//! (activity.rs), сравнение txid с хешем (gateway::tx_hash::same).
//! Кто вызывает: mod.rs (deposit_status).
//! От чего зависит: activity.rs, deposit_net.rs (сеть по currency записи), num.rs, ctx.rs, gateway/tx_hash.rs.
//! Настройки: через activity.rs — venue.history_window_s [poloniex].
//!
//! Официально — Wallets Activity Records GET /wallets/activity?activityType=deposits
//! https://api-docs.poloniex.com/spot/api/private/wallet: поиска по хешу нет — ищется по txid в окне. status — в
//! документации «PENDING, COMPLETED», в SDK (polosdk/spot/rest/wallets.py) — «PENDING or COMPLETE»: принимаются оба
//! написания «зачислен» (урок 2, проверить на живом депозите). Статуса «предварительно зачислено» (как MEXC
//! PRE_SUCCESS, решение 150) в документации нет — удержания вывода (withdraw_hold) у Poloniex нет, пока живой депозит
//! не покажет обратное.

use crate::core::types::{Asset, Transfer, TransferStatus};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::tx_hash;
use crate::storage::journal::Level;

use super::activity::{self, DEPOSITS};
use super::ctx::Ctx;
use super::num;

/// Статус депозита по хешу транзакции. Ошибки: депозит не виден Poloniex, неизвестный статус, окно не задано.
pub async fn deposit_status(ctx: &Ctx, asset: &Asset, tx: &str) -> GatewayResult<Transfer> {
    let list = activity::fetch(ctx, DEPOSITS).await?;
    let rec = list
        .iter()
        .find(|r| num::text_opt(r, "txid").is_some_and(|t| tx_hash::same(&t, tx)))
        .ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::DepositNotCredited,
                None,
                format!("Депозит {tx} пока не виден Poloniex"),
            ))
        })?;
    let status = match num::text(rec, "status")?.as_str() {
        "COMPLETED" | "COMPLETE" => TransferStatus::Credited,
        "PENDING" => TransferStatus::Sent,
        other => {
            return Err(super::errors::bad(
                &format!("неизвестный статус депозита {other}"),
                &rec.to_string(),
            ));
        }
    };
    // Поля сети в записи депозита нет; currency — имя монеты в сети → blockchain справочника (deposit_net.rs, аудит круга
    // Base 29.11.2026). Не определилась — "" и запись в журнал.
    let currency = num::text_opt(rec, "currency").unwrap_or_default();
    let net = super::deposit_net::of(ctx, &asset.ticker, &currency).await?;
    if net.is_none() {
        let m = format!(
            "Poloniex: сеть депозита {tx} не определена — currency «{currency}» не единственная сеть {} в справочнике",
            asset.ticker
        );
        ctx.log(Level::Warn, "venue.transfer", m).await;
    }
    activity::transfer(
        ctx,
        rec,
        &asset.ticker,
        net.as_deref().unwrap_or(""),
        tx,
        status,
    )
}

/// Приватная запись кандидата. Никакого завершения сделки по сумме и времени.
/// Дубли и неизвестная сеть оставляют штатный опрос по хешу отправителя.
pub(super) async fn recent(
    ctx: &Ctx,
    asset: &Asset,
    search: &crate::gateway::contract::DepositSearch,
) -> GatewayResult<Vec<Transfer>> {
    let list = activity::fetch(ctx, DEPOSITS).await?;
    let rows: Vec<_> = list.iter().filter(|row| candidate(row, search)).collect();
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let currencies = super::wallet::one_raw(ctx, &asset.ticker).await?;
    let mut candidates = Vec::new();
    for row in rows {
        let currency = num::text(row, "currency")?;
        let Some(contract) = asset.contract else {
            continue;
        };
        if super::deposit_net::pick(&currencies, &currency).as_deref()
            != Some(search.network.as_str())
            || !super::networks_parse::coins(&currencies)
                .into_iter()
                .filter(|c| {
                    num::text_opt(c, "coin").is_some_and(|s| s.eq_ignore_ascii_case(&asset.ticker))
                })
                .filter_map(|c| c.get("networkList").and_then(serde_json::Value::as_array))
                .flatten()
                .any(|n| verified_network(n, &currency, &search.network, contract))
        {
            continue;
        }
        let id = num::text(row, "depositNumber")?;
        if !candidates.iter().any(|t: &Transfer| t.venue_ref == id) {
            candidates.push(activity::transfer(
                ctx,
                row,
                &asset.ticker,
                &search.network,
                &id,
                TransferStatus::Credited,
            )?);
        }
    }
    Ok(candidates)
}

fn candidate(row: &serde_json::Value, search: &crate::gateway::contract::DepositSearch) -> bool {
    let value = |name| num::text_opt(row, name);
    let evm = |s: &str| {
        s.len() == 42 && s.starts_with("0x") && s[2..].bytes().all(|c| c.is_ascii_hexdigit())
    };
    let address_ok = value("address").is_some_and(|a| {
        a == search.address
            || (evm(&a) && evm(&search.address) && a.eq_ignore_ascii_case(&search.address))
    });
    address_ok
        && matches!(value("status").as_deref(), Some("COMPLETE" | "COMPLETED"))
        && value("depositType").as_deref() == Some("0")
        && value("depositNumber").is_some_and(|id| id.parse::<u64>().is_ok_and(|n| n > 0))
        && num::int(row, "timestamp").is_ok_and(|at| {
            at >= search.started.timestamp() && at <= chrono::Utc::now().timestamp()
        })
        && num::dec(row, "amount").ok() == Some(search.expected)
        && value("txid").is_some_and(|tx| {
            tx_hash::same(&tx, &search.tx)
                && match (tx.split_once(':'), search.tx.split_once(':')) {
                    (Some((_, a)), Some((_, b))) => a == b,
                    _ => true,
                }
        })
}

fn verified_network(
    row: &serde_json::Value,
    currency: &str,
    network: &str,
    contract: alloy_primitives::Address,
) -> bool {
    num::text_opt(row, "coin").is_some_and(|v| v.eq_ignore_ascii_case(currency))
        && num::text_opt(row, "blockchain").as_deref() == Some(network)
        && num::text_opt(row, "contractAddress")
            .and_then(|s| s.parse::<alloy_primitives::Address>().ok())
            == Some(contract)
}

#[cfg(test)]
mod early_credit_tests {
    use super::*;
    #[test]
    fn recorded_poloniex_currency_row_pins_contract_and_network() {
        let recorded: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/data/base_settlement_public_sources.json"
        ))
        .unwrap();
        let row = &recorded["cex"]["Poloniex"]["USDC"]["base_rows"][0];
        let contract = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
            .parse()
            .unwrap();
        assert!(verified_network(row, "USDCBASE", "ETHBASE", contract));
        assert!(!verified_network(row, "USDCBASE", "BSC", contract));
        assert!(!verified_network(row, "USDC", "ETHBASE", contract));
        assert!(!verified_network(
            row,
            "USDCBASE",
            "ETHBASE",
            alloy_primitives::Address::ZERO
        ));
    }
}
