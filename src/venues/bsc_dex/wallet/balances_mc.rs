//! Файл: venues/bsc_dex/wallet/balances_mc.rs
//! Что делает: все балансы кошелька одним eth_call через Multicall3 (решение 113). Раньше balances.rs::all спрашивал
//! узел отдельно про каждый известный токен (~190 eth_call + eth_getBalance) — при темпе bsc.node_http_rps = 20 это
//! ~11 с на один вызов balances(). Здесь BNB (Multicall3.getEthBalance) и balanceOf всех токенов — в одном aggregate3,
//! на одном блоке; при dex.load_batch — частями не больше dex.load_batch вызовов. Решение 121 (A6): частей больше
//! одной — все на одном номере блока (голова eth_blockNumber на момент запроса), а не «latest» каждой части: иначе
//! части читают разные блоки и балансы между собой не сходятся.
//! Проверено 02.11.2026 на живом кошельке бота через bsc-rpc.publicnode.com: 190 вызовов одним eth_call — 0.4 с,
//! 190 из 190 успешны, BNB и USDT совпали с отдельными eth_getBalance и balanceOf.
//! Решение 568 (С9, К16): сбой одного токена не роняет балансы кошелька. Откат balanceOf токена (success = false) и
//! ответ не по ABI (success = true с пустыми данными — адрес без кода) — пропуск только этого токена (units: Err(Skip)
//! у него; Skip и запись журнала — balances_token.rs). Сбой самого aggregate3 и getEthBalance (газ, i = 0) —
//! по-прежнему ошибка всего вызова. Деньги сделок читаются мимо all_units (balances::single, gw.balance).
//! Кто вызывает: wallet/balances.rs (all).
//! От чего зависит: node/multicall.rs, node/call.rs (decode, block_tag), node/rpc.rs (eth_blockNumber), node/abi.rs (IERC20),
//! wallet/balances_token.rs (Skip, виды причин).
//! Настройки: dex.multicall3 [bsc_dex] (не задан — None, balances.rs спрашивает по одному, как раньше),
//! dex.load_batch [bsc_dex] (не задана — одна часть).
//!
//! Multicall3: aggregate3 и getEthBalance(address) — https://github.com/mds1/multicall3 (src/Multicall3.sol);
//! balanceOf(owner) — https://eips.ethereum.org/EIPS/eip-20 ; eth_blockNumber, eth_call с номером блока
//! (BlockNumberOrTag) — https://github.com/ethereum/execution-apis/tree/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth .

// Код вызовов генерирует alloy::sol! — число аргументов задаёт ABI контракта, а не мы.
#![allow(clippy::too_many_arguments)]

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U64, U256};
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::errors;
use super::super::node::abi::IERC20;
use super::super::node::rpc::{self, SOURCE};
use super::super::node::{call, multicall};
use super::balances_token::{NOT_ABI, REVERTED, Skip};

alloy::sol! {
    interface IMulticall3Eth {
        function getEthBalance(address addr) external view returns (uint256 balance);
    }
}

/// BNB (wei) и балансы токенов (в минимальных единицах, в порядке `tokens`) одним eth_call Multicall3 на «latest»;
/// частями (dex.load_batch) — все части на одном номере блока (eth_blockNumber перед первой частью).
/// Принимает: окружение, владельца, адреса токенов. Возвращает: None — dex.multicall3 не задан; у токена — единицы
/// или причина пропуска (решение 568). Ошибки: узел; BadResponse — ответ aggregate3 не по ABI, откат или ответ не по
/// ABI getEthBalance (газ); StaleData — состояния блока у узла уже нет (errors.rs).
pub async fn all_units(
    ctx: &Ctx,
    owner: Address,
    tokens: &[Address],
) -> GatewayResult<Option<(U256, Vec<Units>)>> {
    let Some(mc) = multicall::address(ctx) else {
        return Ok(None);
    };
    let mut calls: Vec<(Address, Bytes)> = Vec::with_capacity(tokens.len() + 1);
    calls.push((
        mc,
        Bytes::from(IMulticall3Eth::getEthBalanceCall { addr: owner }.abi_encode()),
    ));
    let of = Bytes::from(IERC20::balanceOfCall { owner }.abi_encode());
    calls.extend(tokens.iter().map(|t| (*t, of.clone())));
    let part = match ctx.int("dex.load_batch") {
        Ok(n) if n > 0 => n as usize,
        _ => calls.len(),
    };
    // Одна часть — «latest» (один eth_call — один блок). Несколько — номер головы, общий для всех частей.
    let block = if calls.len() > part {
        let n: U64 = rpc::call(ctx, "eth_blockNumber", json!([])).await?;
        call::block_tag(n.to())
    } else {
        "latest".to_string()
    };
    let mut raw = Vec::with_capacity(calls.len());
    for chunk in calls.chunks(part) {
        raw.extend(multicall::aggregate(ctx, mc, chunk, &block).await?);
    }
    units(raw).map(Some)
}

/// Баланс токена в минимальных единицах или причина пропуска (решение 568).
pub type Units = Result<U256, Skip>;

/// Разбор ответов aggregate3 по вызовам (первый — getEthBalance, дальше balanceOf токенов по порядку) — решение 568.
/// Принимает: ответы multicall::decode. Возвращает: газ (wei) и по токену — единицы или Skip.
/// Ошибки: BadResponse — ответа газа нет, он откатился или не по ABI (газ — ошибка всего вызова, как раньше).
pub fn units(raw: Vec<Result<Bytes, String>>) -> GatewayResult<(U256, Vec<Units>)> {
    let mut it = raw.into_iter();
    let gas = match it.next() {
        Some(Ok(bytes)) => call::decode::<IMulticall3Eth::getEthBalanceCall>(&bytes)?,
        Some(Err(why)) => {
            return Err(errors::bad(
                &format!("getEthBalance через Multicall3: {why}"),
                SOURCE,
                "",
            ));
        }
        None => {
            return Err(errors::bad(
                "aggregate3: нет ответа getEthBalance",
                SOURCE,
                "",
            ));
        }
    };
    let out = it
        .map(|r| match r {
            Ok(bytes) => call::decode::<IERC20::balanceOfCall>(&bytes).map_err(|e| Skip {
                why: NOT_ABI,
                text: e.message,
            }),
            Err(why) => Err(Skip {
                why: REVERTED,
                text: format!("balanceOf через Multicall3: {why}"),
            }),
        })
        .collect();
    Ok((gas, out))
}
