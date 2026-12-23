//! Файл: venues/bsc_dex/allow/supply.rs
//! Что делает: решение 586 (критика, п. 3) — «без ограничения» по выпуску монеты: totalSupply и decimals монет строк
//! списка на том же блоке, что остатки, той же пачкой Multicall3 (allow/read.rs batch). Остаток больше всего выпуска —
//! разрешение не ограничивает ничего, хотя это и не ровно максимум типа: USDT BSC уменьшает и бесконечное разрешение, у
//! UNI максимум 2^96 − 1. Порогов в коде нет. totalSupply не прочитан или равен 0 — сравнить не с чем: остаётся число и
//! отметка supply_unread. Сбой узла на всей пачке список не роняет: остатки уже прочитаны.
//! Кто вызывает: allow/read.rs. От чего зависит: allow/read.rs (batch), node/{abi, call}.rs, num.rs.
//! Настройки: как allow/read.rs batch.
//!
//! ERC-20 totalSupply — https://eips.ethereum.org/EIPS/eip-20 (раздел «totalSupply»).

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::allowances::AllowanceRow;

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::node::call;
use super::super::num;
use super::read::batch;

alloy::sol! {
    interface ISupply {
        function totalSupply() external view returns (uint256);
    }
}

/// Монеты строк без повторов. Ошибок нет.
pub fn tokens(rows: &[AllowanceRow]) -> Vec<Address> {
    let mut out: Vec<Address> = rows.iter().map(|r| r.token).collect();
    out.sort();
    out.dedup();
    out
}

/// Вызовы монеты: totalSupply и decimals. Ошибок нет.
pub fn calls(token: Address) -> [(Address, Bytes); 2] {
    [
        (token, Bytes::from(ISupply::totalSupplyCall {}.abi_encode())),
        (token, Bytes::from(IERC20::decimalsCall {}.abi_encode())),
    ]
}

/// Проставляет строкам монеты `token` «без ограничения», отметку и количество в монетах по ответам calls. Ошибок нет.
pub fn apply(rows: &mut [AllowanceRow], token: Address, supply: &Result<Bytes, String>, decimals: &Result<Bytes, String>) {
    let supply = supply.as_ref().ok().and_then(|b| call::decode::<ISupply::totalSupplyCall>(b).ok()).filter(|s| !s.is_zero());
    let decimals = decimals.as_ref().ok().and_then(|b| call::decode::<IERC20::decimalsCall>(b).ok());
    for r in rows.iter_mut().filter(|r| r.token == token) {
        let Ok(amount) = r.amount.parse::<U256>() else {
            continue;
        };
        r.unlimited |= supply.is_some_and(|s| amount > s);
        r.supply_unread = supply.is_none();
        r.coins = decimals.and_then(|d| num::to_decimal(amount, d)).map(|c| c.normalize().to_string());
    }
}

/// Читает выпуск и decimals монет строк и проставляет их (apply). Ошибок нет: пачка не прочитана — у всех строк число и
/// отметка, причина — в журнале процесса.
pub async fn read(ctx: &Ctx, rows: &mut [AllowanceRow], block: u64) {
    let tokens = tokens(rows);
    let list: Vec<(Address, Bytes)> = tokens.iter().flat_map(|t| calls(*t)).collect();
    let raw = batch(ctx, &list, block).await;
    settle(rows, &tokens, raw.map_err(|e| e.message));
}

/// Ответы пачки (по два на монету, порядок calls) или её сбой → строкам. Ошибок нет.
pub fn settle(rows: &mut [AllowanceRow], tokens: &[Address], raw: Result<Vec<Result<Bytes, String>>, String>) {
    let raw = raw.unwrap_or_else(|why| {
        tracing::warn!(%why, "разрешения: выпуск монет не прочитан");
        vec![Err(why); tokens.len() * 2]
    });
    for (token, r) in tokens.iter().zip(raw.chunks_exact(2)) {
        apply(rows, *token, &r[0], &r[1]);
    }
}
