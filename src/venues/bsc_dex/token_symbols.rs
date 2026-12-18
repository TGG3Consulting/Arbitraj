//! Файл: venues/bsc_dex/token_symbols.rs
//! Что делает: решение 561 — symbol() токенов сети площадки на свежем блоке для признака «единица тикера биржи не
//! подтверждена» (ядро core/unit_symbols.rs, core/ticker_unit.rs). Символ только сравнивается с тикером биржи — числа
//! из него нет. По стандарту EIP-20 symbol() — OPTIONAL (https://eips.ethereum.org/EIPS/eip-20): откат и ответ не по
//! ABI `string` (bytes32 у старых токенов) — это ответ «символа нет» (NotString), а не сбой.
//! Пачки: call::try_chunks частями по dex.verify_batch (Multicall3 с allowFailure, деление по «out of gas» — базовое,
//! node/multicall_split.rs). Часть, на которой упал узел, перечитывается пачкой JSON-RPC (call::independent: у каждого
//! вызова свой итог), а если упала и пачка — по одному вызову: один «тяжёлый» токен не губит соседей (NodeFailed — только
//! у него).
//! Кто вызывает: venues/bsc_dex/venue.rs (Venue::token_symbols).
//! От чего зависит: ctx.rs (настройки площадки), node/call.rs (try_chunks, independent, decode), node/abi.rs (IERC20).
//! Настройки: dex.verify_batch (размер части; не задана — NotConfigured).

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes};

use crate::gateway::contract::SymbolRead;
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::node::abi::IERC20;
use super::node::call;

/// Что делает: symbol() каждого токена на блоке «latest». Принимает: окружение площадки, адреса токенов.
/// Возвращает: итог по каждому токену в том же порядке. Ошибки: NotConfigured (dex.verify_batch), Internal (настройки);
/// сбои узла — не ошибка вызова, а NodeFailed у затронутых токенов.
pub async fn read(ctx: &Ctx, tokens: &[Address]) -> GatewayResult<Vec<SymbolRead>> {
    let size = usize::try_from(ctx.int("dex.verify_batch")?).unwrap_or(usize::MAX);
    let input = Bytes::from(IERC20::symbolCall {}.abi_encode());
    let calls: Vec<(Address, Bytes)> = tokens.iter().map(|t| (*t, input.clone())).collect();
    let pieces = call::try_chunks(ctx, &calls, "latest", size).await;
    let mut out = Vec::with_capacity(calls.len());
    let mut failed: Vec<usize> = Vec::new();
    for (i, p) in pieces.into_iter().enumerate() {
        match p {
            Ok(answer) => out.push(answer_of(answer)),
            Err(e) => {
                failed.push(i);
                out.push(SymbolRead::NodeFailed(e));
            }
        }
    }
    if failed.is_empty() {
        return Ok(out);
    }
    let again: Vec<(Address, Bytes)> = failed.iter().map(|i| calls[*i].clone()).collect();
    match call::independent(ctx, &again, "latest").await {
        Ok(list) => {
            for (i, a) in failed.iter().zip(list) {
                out[*i] = answer_of(a);
            }
        }
        Err(_) => {
            for i in failed {
                out[i] = match call::independent(ctx, std::slice::from_ref(&calls[i]), "latest").await {
                    Ok(mut one) if one.len() == 1 => answer_of(one.remove(0)),
                    Ok(_) => SymbolRead::NodeFailed("узел вернул не один ответ на один вызов".into()),
                    Err(e) => SymbolRead::NodeFailed(e.message),
                };
            }
        }
    }
    Ok(out)
}

/// Что делает: итог одного ответа. Принимает: байты ответа или текст отката. Возвращает: Symbol — непустая строка по ABI
/// `string`; NotString — откат, не строка, пустая строка. Ошибок нет.
pub fn answer_of(answer: Result<Bytes, String>) -> SymbolRead {
    match answer {
        Err(revert) => SymbolRead::NotString(format!("откат symbol(): {revert}")),
        Ok(bytes) => match call::decode::<IERC20::symbolCall>(&bytes) {
            Ok(s) if !s.trim().is_empty() => SymbolRead::Symbol(s),
            Ok(_) => SymbolRead::NotString("symbol() пуст".into()),
            Err(e) => SymbolRead::NotString(format!("symbol() не строка: {}", e.message)),
        },
    }
}
