//! Файл: venues/bsc_dex/wallet/balances.rs
//! Что делает: балансы кошелька бота — BNB на газ (eth_getBalance) и все известные токены (ERC-20 balanceOf).
//! Решение 113: все балансы — одним eth_call Multicall3 (balances_mc.rs; dex.multicall3 не задан — по одному, как
//! раньше); баланс одного актива (контракт balance — предпроверка, USDT перед покупкой, перегон) — 1–2 запроса.
//! Решение 568 (С9, К16): в all() сбой одного токена (откат balanceOf, ответ не по ABI, отказ decimals) — пропуск его
//! строки с одной записью журнала dex.balances за запуск; газ и сбой узла — ошибка, как раньше; single — без изменений.
//! Кто вызывает: venue.rs (контракт: balances, balance), connection.rs (BNB в «Проверить подключение»), exec/* (факт).
//! От чего зависит: ctx.rs, node/rpc.rs, node/call.rs, node/abi.rs, tokens.rs, num.rs, wallet/signer.rs,
//! wallet/balances_mc.rs.
//! Настройки: узел — bsc.node_http_url; dex.multicall3, dex.load_batch (через balances_mc.rs).
//!
//! eth_getBalance(address, block) → wei —
//! https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/state.yaml ;
//! balanceOf(owner) — https://eips.ethereum.org/EIPS/eip-20 .

use alloy_primitives::{Address, U256};
use futures_util::future::join_all;
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::Balance;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::node::{call, rpc};
use super::super::num;
use super::super::tokens::{Token, Tokens};
use super::balances_mc as mc;
use super::signer;

// Решение 416 (ревью шага 1): тикер монеты газа — настройка площадки dex.gas_ticker (venues/bsc_dex/gas_ticker.rs), а
// не константа «BNB»; ядро называет газ тем же тикером (core/gas_ticker.rs).

/// Баланс BNB кошелька.
/// Принимает: адрес. Возвращает: BNB. Ошибки: узел; BadResponse — сумма не помещается в Decimal.
pub async fn bnb(ctx: &Ctx, owner: Address) -> GatewayResult<Decimal> {
    let wei: U256 = rpc::call(ctx, "eth_getBalance", json!([owner, "latest"])).await?;
    wei_to_bnb(ctx, wei)
}

/// Баланс одного токена в минимальных единицах (для проверки факта сделки).
/// Принимает: токен, владельца. Возвращает: U256. Ошибки: узел, контракт.
pub async fn token_units(ctx: &Ctx, token: Address, owner: Address) -> GatewayResult<U256> {
    call::view(ctx, token, &IERC20::balanceOfCall { owner }, "latest").await
}

/// Все балансы кошелька: BNB и каждый известный токен.
/// Принимает: список токенов. Возвращает: балансы (locked = 0: у кошелька нет заблокированных сумм; исключение —
/// обёртка нативной монеты WBNB в строке BNB, решение 62).
/// Решение 568: токен с откатом balanceOf, ответом не по ABI или отказом decimals — без строки (одна запись журнала
/// dex.balances за запуск); прежнее «ошибка по любому токену — ошибка целиком» снято. Деньги сделок читаются мимо all.
/// Ошибки: ключ кошелька, газ, узел (связь, таймаут, лимит, StaleData — balances_mc::token_fault).
pub async fn all(ctx: &Ctx, tokens: &Tokens) -> GatewayResult<Vec<Balance>> {
    // Решение 416: строка газа — тикер dex.gas_ticker площадки; не задана — балансов нет, точная причина.
    let gas = super::super::gas_ticker::read(ctx)?;
    let owner = signer::address(ctx)?;
    let list = tokens.all();
    let addrs: Vec<Address> = list.iter().map(|t| t.address).collect();
    // Решение 113: одним eth_call Multicall3; не задан — по одному запросу на токен, как раньше.
    let (bnb_free, found) = match mc::all_units(ctx, owner, &addrs).await? {
        Some((wei, units)) => {
            let mut out = Vec::with_capacity(list.len());
            for (t, u) in list.iter().zip(units) {
                out.push(match u {
                    Ok(u) => {
                        let r = to_coins(ctx, tokens, t, u)
                            .await
                            .map_err(|e| (e, mc::DECIMALS));
                        mc::keep(ctx, &t.ticker, t.address, r).await?
                    }
                    Err(skip) => {
                        mc::note(ctx, &t.ticker, t.address, &skip).await;
                        None
                    }
                });
            }
            (wei_to_bnb(ctx, wei)?, out)
        }
        None => {
            let bnb_free = bnb(ctx, owner).await?;
            let mut out = Vec::with_capacity(list.len());
            let all = join_all(list.iter().map(|t| one_of(ctx, tokens, t, owner))).await;
            for (t, r) in list.iter().zip(all) {
                out.push(mc::keep(ctx, &t.ticker, t.address, r).await?);
            }
            (bnb_free, out)
        }
    };
    let mut out = vec![balance(ctx, &gas, bnb_free)];
    let native = super::super::exec::native::wrapped(ctx);
    for (t, free) in list.iter().zip(found).filter_map(|(t, f)| Some((t, f?))) {
        // Нативная монета (решение 62): WBNB — та же монета BNB, но на газ и нативный перевод не годится без
        // UNWRAP — в locked строки BNB (сверка ядра считает free + locked, газ — только free).
        if is_native_row(&native, t, &gas) {
            out[0].locked += free;
            continue;
        }
        out.push(balance(ctx, &t.ticker, free));
    }
    Ok(out)
}

/// Баланс одного актива (решение 113) — та же строка, что дал бы all(), но 1–2 запроса вместо запроса по каждому
/// токену. BNB: eth_getBalance (free) и, если WBNB нативной монеты в списке токенов, его balanceOf (locked, решение 62).
/// Токен: его balanceOf. Принимает: тикер монеты DEX или адрес её контракта «0x…» (решение 211: монета — адрес; тикер
/// DEX — показное имя монеты ядра). Возвращает: None — актива нет среди известных токенов.
/// Ошибки: ключ кошелька, узел, контракт.
pub async fn single(ctx: &Ctx, tokens: &Tokens, asset: &str) -> GatewayResult<Option<Balance>> {
    let owner = signer::address(ctx)?;
    let list = tokens.all();
    // Решение 416: строка газа — тикер dex.gas_ticker (не задана — газа среди активов нет, токены — как раньше).
    let gas = super::super::gas_ticker::read(ctx).ok();
    if let Some(g) = gas.as_deref().filter(|g| *g == asset) {
        let native = super::super::exec::native::wrapped(ctx);
        let mut row = balance(ctx, g, bnb(ctx, owner).await?);
        for t in list.iter().filter(|t| is_native_row(&native, t, g)) {
            row.locked += one(ctx, tokens, t, owner).await?;
        }
        return Ok(Some(row));
    }
    // Решение 211: адрес контракта — главный ключ; тикер — как раньше (контракт шлюза balance(&str)).
    let by_addr = asset.parse::<Address>().ok();
    match list
        .iter()
        .find(|t| by_addr == Some(t.address) || (by_addr.is_none() && t.ticker == asset))
    {
        Some(t) => Ok(Some(balance(
            ctx,
            &t.ticker,
            one(ctx, tokens, t, owner).await?,
        ))),
        None => Ok(None),
    }
}

/// Токен — обёртка нативной монеты (WBNB под тикером BNB, решение 62): его баланс идёт в locked строки BNB. Ошибок нет.
fn is_native_row(native: &Option<(String, Address)>, t: &Token, gas: &str) -> bool {
    native.as_ref() == Some(&(t.ticker.clone(), t.address)) && t.ticker == gas
}

/// wei → BNB. Ошибки: BadResponse — не помещается в Decimal.
fn wei_to_bnb(ctx: &Ctx, wei: U256) -> GatewayResult<Decimal> {
    num::to_decimal(wei, num::BNB_DECIMALS).ok_or_else(|| {
        ctx.err(
            ErrorCode::BadResponse,
            format!(
                "Баланс {} {wei} wei не помещается в Decimal",
                super::super::gas_ticker::label(ctx)
            ),
        )
    })
}

/// Минимальные единицы токена → монеты (decimals из кэша или контракта). Ошибки: узел, не помещается в Decimal.
async fn to_coins(ctx: &Ctx, tokens: &Tokens, t: &Token, units: U256) -> GatewayResult<Decimal> {
    let d = tokens.decimals(ctx, t.address).await?;
    num::to_decimal(units, d).ok_or_else(|| {
        ctx.err(
            ErrorCode::BadResponse,
            format!("Баланс {} ({units}) не помещается в Decimal", t.ticker),
        )
    })
}

/// Баланс одного токена в монетах. Ошибки: узел, контракт, не помещается в Decimal.
async fn one(ctx: &Ctx, tokens: &Tokens, t: &Token, owner: Address) -> GatewayResult<Decimal> {
    let units = token_units(ctx, t.address, owner).await?;
    to_coins(ctx, tokens, t, units).await
}

/// Баланс одного токена в монетах для all (решение 568): ошибка — с видом причины (balanceOf или decimals).
async fn one_of(
    ctx: &Ctx,
    tokens: &Tokens,
    t: &Token,
    owner: Address,
) -> Result<Decimal, (GatewayError, &'static str)> {
    let units = token_units(ctx, t.address, owner).await.map_err(|e| {
        let why = mc::balance_why(&e);
        (e, why)
    })?;
    to_coins(ctx, tokens, t, units)
        .await
        .map_err(|e| (e, mc::DECIMALS))
}

/// Строка баланса в формате ядра.
fn balance(ctx: &Ctx, asset: &str, free: Decimal) -> Balance {
    Balance {
        venue: ctx.venue(),
        asset: asset.to_string(),
        free,
        locked: Decimal::ZERO,
    }
}
