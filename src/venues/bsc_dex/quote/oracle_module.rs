//! Файл: venues/bsc_dex/quote/oracle_module.rs
//! Что делает: решение 585 ч. 4 (критика 6e663c336, Б1) — квотер оракульных AMM (nabla_module, brownfi_v2_module,
//! brownfi_v3_module): выход на точный вход отвечает закреплённый модуль шага (dex.router) одним eth_call — тот же ответ в
//! лесенке (pools/oracle_read.rs), сверке (quoter_calls.rs, quoter.rs), пробе налога (probe_quote.rs) и хвосте сухой сделки:
//! • Nabla — NablaModule.quote(роутер, вход, выход, сумма): Portal.quoteSwapExactTokensForTokens с ценами адаптера роутера
//!   на том же блоке;
//! • BrownFi — BrownFiModule.quote(пара, вход, сумма, шаги): бинпоиск пробных swap; вход лежит на модуле — подмена слота
//!   баланса токена (stateDiff; слот находит exec/presell_slot_find.rs при первом чтении пула).
//!
//! Кто вызывает: quote/{market_selection, quoter, v2_pair_probe}.rs, exec/dry_surplus_tail.rs, check/{probe, probe_calls,
//! probe_exec}.rs, pools/oracle_read.rs, exec/executor/entry_module.rs (steps).
//! От чего зависит: ctx.rs, exec/presell_slot{,_find}.rs, check/simulate.rs (Override, CallResult).
//! Настройки: dex.router, dex.oracle_amm_search_steps [DEX].

use alloy::sol_types::{SolCall, SolEvent};
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::{Value, json};

use super::super::check::simulate::{CallResult, Override};
use super::super::ctx::Ctx;
use super::super::exec::{presell_slot, presell_slot_find};
use super::super::pools::families::Family;
use super::super::pools::family_variant::Variant;
use super::super::pools::registry::Entry;
use crate::gateway::errors::{ErrorCode, GatewayResult};

/// Настройка числа шагов бинпоиска выхода (котировка и исполнение модуля).
pub const STEPS: &str = "dex.oracle_amm_search_steps";

/// ABI модулей и событий (аргументы событий — по исходникам).
#[allow(clippy::too_many_arguments)]
mod abi {
    alloy::sol! {
        interface INablaModule {
            function quote(address router, address tokenIn, address tokenOut, uint256 amountIn) external view returns (uint256);
        }
        interface IBrownFiModule {
            function quote(address pair, address tokenIn, uint256 amountIn, uint256 steps) external returns (uint256);
        }
        /// События обмена: роутер Nabla (подпись — по topic записи), пары BrownFi (исходники Sourcify 42161, exact_match).
        interface INablaRouterEvents {
            event Swap(address indexed sender, uint256 amountIn, uint256 amountOut, address tokenIn, address tokenOut, address indexed to);
        }
        interface IBrownFiV2Events {
            event Swap(address indexed sender, uint256 amount0In, uint256 amount1In, uint256 amount0Out, uint256 amount1Out, uint256 price0, uint256 price1, address indexed to);
        }
        interface IBrownFiV3Events {
            event Swap(address indexed sender, uint256 amount0In, uint256 amount1In, uint256 amount0Out, uint256 amount1Out, uint256 amount0OutRequested, uint256 amount1OutRequested, uint256 pythPrice0, uint256 pythPrice1, uint256 ammPrice, uint256 adjPrice, uint256 sPrice0, uint256 sPrice1, address indexed to);
        }
    }
}
use abi::{IBrownFiModule, IBrownFiV2Events, IBrownFiV3Events, INablaModule, INablaRouterEvents};

/// Шаги бинпоиска BrownFi. Ошибки: NotConfigured — не заданы или вне 1…255.
pub(in crate::venues::bsc_dex) fn steps(ctx: &Ctx, id: &str) -> GatewayResult<u64> {
    let n = ctx.dex_int(STEPS, id)?;
    (1..=255).contains(&n).then_some(n).ok_or_else(|| ctx.not_set(STEPS, format!("{STEPS}: нужно 1…255, задано {n}")))
}

/// Данные вызова quote модуля. Принимает: окружение, вид, адрес пула (Nabla — роутер, BrownFi — пара), токены входа и
/// выхода, сумму. Ошибки: NotConfigured (шаги).
pub(in crate::venues::bsc_dex) fn ask(ctx: &Ctx, f: &Family, pool: Address, (input, output): (Address, Address), amount: U256) -> GatewayResult<Bytes> {
    Ok(if f.variant == Variant::Nabla {
        INablaModule::quoteCall { router: pool, tokenIn: input, tokenOut: output, amountIn: amount }.abi_encode().into()
    } else {
        let steps = U256::from(steps(ctx, f.id)?);
        IBrownFiModule::quoteCall { pair: pool, tokenIn: input, amountIn: amount, steps }.abi_encode().into()
    })
}

/// Адрес и данные квотера пула (market_selection.rs wallet_quoter). Ошибки: NoRoute — токен не пары; NotConfigured.
pub(super) fn request(ctx: &Ctx, e: &Entry, token_in: Address, amount: U256) -> GatewayResult<(Address, Bytes)> {
    let (a, b) = (e.pool.token0, e.pool.token1);
    let path = if token_in == a { (a, b) } else { (b, a) };
    if token_in != path.0 {
        return Err(ctx.err(ErrorCode::NoRoute, "Оракульный AMM: валюта входа не из пары"));
    }
    Ok((ctx.dex_addr("dex.router", e.family.id)?, ask(ctx, e.family, e.pool.reference.address(), path, amount)?))
}

/// Выход из ответа quote: одно слово больше нуля (0 у BrownFi — ни одна проба не прошла). Ошибок нет.
pub(in crate::venues::bsc_dex) fn payout(raw: &[u8]) -> Option<U256> {
    (raw.len() == 32).then(|| U256::from_be_slice(raw)).filter(|v| !v.is_zero())
}

/// Подмена баланса входа модулю BrownFi по найденным слотам обоих токенов пары; у прочих видов — пусто. Сумма — половина
/// u128: больше любого входа, старшие биты слова (флаги токена) — нули. Ошибки: NoRoute — слот токена ещё не найден.
pub(in crate::venues::bsc_dex) fn credits(ctx: &Ctx, f: &Family, tokens: (Address, Address)) -> GatewayResult<Vec<Override>> {
    if !f.variant.brownfi() {
        return Ok(Vec::new());
    }
    let module = ctx.dex_addr("dex.router", f.id)?;
    [tokens.0, tokens.1]
        .into_iter()
        .map(|t| {
            let slot = presell_slot_find::cached(ctx.place.id, t)
                .ok_or_else(|| ctx.err(ErrorCode::NoRoute, format!("BrownFi: слот баланса токена {t:#x} не найден — котировки модуля нет")))?;
            Ok(presell_slot::credit(t, module, slot, U256::from(u128::MAX >> 1)))
        })
        .collect()
}

/// Подмены симуляции (`over`) с балансом входа модулю пула. Ошибки: как credits.
pub(in crate::venues::bsc_dex) fn with_credits(ctx: &Ctx, e: &Entry, mut over: Vec<Override>) -> GatewayResult<Vec<Override>> {
    over.extend(credits(ctx, e.family, (e.pool.token0, e.pool.token1))?);
    Ok(over)
}

/// Параметры eth_call: вызов, блок и (BrownFi) третьим — подмена баланса входа модулю. Ошибки: как credits.
pub(in crate::venues::bsc_dex) fn params(ctx: &Ctx, f: &Family, tokens: (Address, Address), tx: Value, block: &str) -> GatewayResult<Value> {
    let over = credits(ctx, f, tokens)?;
    if over.is_empty() {
        return Ok(json!([tx, block]));
    }
    let map: serde_json::Map<String, Value> = over
        .iter()
        .map(|o| {
            let slots: serde_json::Map<String, Value> = o.state.iter().map(|(k, v)| (format!("{k:#x}"), json!(v))).collect();
            (format!("{:#x}", o.address), json!({"stateDiff": slots}))
        })
        .collect();
    Ok(json!([tx, block, map]))
}

/// topic0 события обмена пула вида (проба: обмен сделал сам пул). None — вид не оракульный AMM. Ошибок нет.
pub(in crate::venues::bsc_dex) fn swap_topic(v: Variant) -> Option<B256> {
    match v {
        Variant::Nabla => Some(INablaRouterEvents::Swap::SIGNATURE_HASH),
        Variant::BrownFiV2 => Some(IBrownFiV2Events::Swap::SIGNATURE_HASH),
        Variant::BrownFiV3 => Some(IBrownFiV3Events::Swap::SIGNATURE_HASH),
        _ => None,
    }
}

/// Квотер пула отказал на сумму пробы (цена устарела, предел покрытия, нет выхода): откат обмена — свойство пула, а не
/// монеты. Принимает: пул, итог вызова quote. Ошибок нет.
pub(in crate::venues::bsc_dex) fn refused(e: &Entry, quote: &CallResult) -> bool {
    e.family.variant.oracle_amm() && (!quote.ok() || payout(&quote.return_data).is_none())
}
