//! Файл: venues/bsc_dex/pools/load_woo.rs
//! Что делает: чтение состояния пары WooFi WooPPV2 (решение 122 F, 3) на блоке: состояние оракула по базовой монете
//! (`state(base)` — цена, спред, коэффициент, «цена пригодна»; откат — оракул на паузе или монета не поддержана →
//! цена непригодна), пауза общего контракта (`paused()`), его оракул (`wooracle()` — должен совпасть с dex.oracle) и первая
//! сторона лесенки — одним try_many (Multicall3); рядом, не дожидаясь ответа, адрес реализации прокси — eth_getStorageAt
//! слота EIP-1967 на том же блоке; вторая сторона лесенки — следующим шагом. Перед сделкой это 3 запроса в 2 шага (было
//! 4 в 4; решение 596, И7). Меньше нельзя: суммы второй стороны — ответы первой на том же блоке. Оракул, реализация или
//! пауза не те — отказ или пустая лесенка (котировки нет), дополнительных запросов нет. Своей
//! математики обмена нет (развёрнутая реализация и новый оракул не опубликованы) — состояние нужно для свежести,
//! паузы и закреплённой реализации; выход — по лесенке ответов квотера контракта query (load_woo_ladder.rs).
//! Кто вызывает: pools/load.rs (ветка Proto::WooPP); перечитывается на каждом новом блоке (pools/session.rs) — у
//! оракула нет событий.
//! От чего зависит: ctx.rs, node/call.rs, node/rpc.rs, abi_woo.rs.
//! Настройки: dex.oracle, dex.pool_implementation, dex.pmm_ladder_usd, dex.pmm_ladder_counter [DEX].
//!
//! Источники: abi_woo.rs (IWooPPV2.sol, IWooracleV2_2.sol woonetwork/WooPoolV2 f73a0f64; EIP-1967);
//! eth_getStorageAt — execution-apis 16caee27 src/eth/state.yaml.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::json;

use crate::core::types::{OraclePmmData, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::{call, rpc};
use super::super::pools::families::Family;
use super::super::tokens::Tokens;
use super::abi_woo::{IWooPP, IWooracle, implementation_slot};
use super::registry::Registry;
use super::{ladder_counter, load_woo_ladder};

/// Состояние пары на блоке. Принимает: окружение, токены, реестр (курс встречного к USDT для лесенки, решение 306), вид, общий контракт, базовую монету, пару (token0, token1),
/// тег (лесенка — у пары с USDT площадки, решение 297; при dex.pmm_ladder_counter = да — и не с USDT, решение 306: ladder_counter.rs). Ошибки: узел, ответ не по ABI, не задана dex.oracle, оракул пула не тот (InvalidAddress).
#[allow(clippy::too_many_arguments)]
pub async fn load(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    f: &Family,
    pool: Address,
    coin: Address,
    pair: (Address, Address),
    tag: &str,
) -> GatewayResult<PoolState> {
    let oracle = ctx.dex_addr("dex.oracle", f.id)?;
    let pinned = ctx.dex_addr("dex.pool_implementation", f.id).ok();
    let quote = if pair.0 == coin { pair.1 } else { pair.0 };
    // Реализация не закреплена — лесенки не будет, её вызовов в пачке нет. Ошибка сумм важна только живой паре (ниже).
    let sizes = match pinned {
        Some(_) => ladder_counter::amounts(ctx, tokens, reg, f.id, quote).await,
        None => Ok(Vec::new()),
    };
    let amounts = sizes.as_deref().unwrap_or(&[]);
    let mut calls: Vec<(Address, Bytes)> = vec![
        (
            oracle,
            IWooracle::stateCall { base: coin }.abi_encode().into(),
        ),
        (pool, IWooPP::pausedCall {}.abi_encode().into()),
        (pool, IWooPP::wooracleCall {}.abi_encode().into()),
    ];
    let own = calls.len();
    calls.extend(load_woo_ladder::calls(pool, quote, coin, amounts));
    let (got, word): (_, B256) = tokio::try_join!(
        call::try_many(ctx, &calls, tag),
        rpc::call(
            ctx,
            "eth_getStorageAt",
            json!([pool, implementation_slot(), tag])
        )
    )?;
    let bad = |what: String| ctx.err(ErrorCode::BadResponse, format!("WooPPV2 {pool}: {what}"));
    if got.len() != calls.len() {
        return Err(bad(format!("ответов {} из {}", got.len(), calls.len())));
    }
    let ok = |i: usize| {
        got[i]
            .as_ref()
            .map_err(|r| bad(format!("вызов {i} откатился: {r}")))
    };
    let have = call::decode::<IWooPP::wooracleCall>(ok(2)?)?;
    if have != oracle {
        return Err(ctx.err(
            ErrorCode::InvalidAddress,
            format!(
                "WooPPV2 {pool}: оракул пула {have:#x} ≠ dex.oracle {oracle:#x} — сверить и вписать"
            ),
        ));
    }
    let paused = call::decode::<IWooPP::pausedCall>(ok(1)?)?;
    let (price, spread, coeff, feasible) = match &got[0] {
        Ok(b) => {
            let s = call::decode::<IWooracle::stateCall>(b)?;
            (
                U256::from(s.price),
                U256::from(s.spread),
                U256::from(s.coeff),
                s.woFeasible,
            )
        }
        // Откат state(): оракул на паузе или монета не поддержана — цена непригодна, сделки нет.
        Err(_) => (U256::ZERO, U256::ZERO, U256::ZERO, false),
    };
    let implementation = Address::from_word(word);
    // Лесенка цен пула (load_woo_ladder.rs) — только у пригодной пары с закреплённой реализацией: пауза, непригодная
    // цена оракула или сменившаяся реализация прокси — лесенки нет, котировки нет.
    let live = !paused && feasible && pinned == Some(implementation);
    let (ladder_quote_in, ladder_base_in) = if live {
        let first = load_woo_ladder::points(sizes.as_deref().map_err(Clone::clone)?, &got[own..])?;
        let back = load_woo_ladder::back(ctx, pool, (coin, quote), &first, tag).await?;
        (first, back)
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(PoolState::OraclePmm(Box::new(OraclePmmData {
        price,
        spread,
        coeff,
        feasible,
        paused,
        implementation,
        base_is_token0: pair.0 == coin,
        ladder_quote_in,
        ladder_base_in,
        shared_accounts: Vec::new(),
        pool_token0: None,
    })))
}

#[cfg(test)]
#[path = "load_woo_tests.rs"]
mod tests;
