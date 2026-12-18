//! Файл: venues/bsc_dex/wallet/balances_token.rs
//! Что делает: решение 568 (С9, К16; ревью этапа 4) — чтение одного токена для balances::all с границей «сбой узла /
//! ошибка токена». Сбой узла (связь, таймаут, 5xx, 429, HTTP 400/404/413, «header not found», −32005, нечитаемое
//! тело, StaleData — всё, что вернул rpc::call, кроме отката) — ошибка всего чтения балансов, как до решения 568.
//! Ошибка токена — пропуск только его строки: откат вызова (SwapReverted — «execution reverted», errors.rs from_rpc)
//! и ответ не по ABI при локальном разборе (call::decode: пустой ответ адреса без кода), баланс вне Decimal. Запись
//! журнала dex.balances — одна на (площадка, токен, вид причины) за запуск (note): балансы читаются часто — без потока
//! одинаковых строк.
//! Кто вызывает: wallet/balances.rs (all: one_of, coins, keep), wallet/balances_mc.rs (Skip, виды причин).
//! От чего зависит: node/rpc.rs (eth_call), node/call.rs (decode), node/abi.rs (IERC20), tokens.rs (кэш decimals),
//! num.rs, storage/journal.rs.
//! Настройки: нет (узел — bsc.node_http_url через rpc.rs).
//!
//! balanceOf / decimals — https://eips.ethereum.org/EIPS/eip-20 ; eth_call — execution-apis src/eth/execute.yaml
//! (https://github.com/ethereum/execution-apis/tree/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth).

use std::collections::HashSet;
use std::sync::Mutex;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;
use serde_json::json;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::node::{call, rpc};
use super::super::num;
use super::super::tokens::{Token, Tokens};

/// Вид причины: откат balanceOf (Multicall3 success = false; одиночный eth_call — «execution reverted»).
pub const REVERTED: &str = "откат balanceOf";
/// Вид причины: ответ balanceOf не по ABI (пустые данные — адрес без кода).
pub const NOT_ABI: &str = "ответ balanceOf не по ABI";
/// Вид причины: откат или ответ не по ABI у decimals(), баланс не помещается в Decimal.
pub const DECIMALS: &str = "decimals";

/// Причина пропуска токена: вид — ключ «одной записи» журнала (постоянный, без чисел ответа), текст — для человека.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    pub why: &'static str,
    pub text: String,
}

/// Ответ узла на eth_call токена → значение / пропуск / ошибка всего чтения. Чистая функция.
/// Принимает: итог rpc::call (байты result или ошибка шлюза), вид причины при откате и при ответе не по ABI.
/// Возвращает: Ok(Ok(значение)), Ok(Err(Skip)) — ошибка токена. Ошибки: любой сбой узла, кроме отката (SwapReverted).
pub fn token_answer<C: SolCall>(
    answer: GatewayResult<Bytes>,
    reverted: &'static str,
    not_abi: &'static str,
) -> GatewayResult<Result<C::Return, Skip>> {
    match answer {
        Ok(bytes) => Ok(call::decode::<C>(&bytes).map_err(|e| Skip {
            why: not_abi,
            text: e.message,
        })),
        Err(e) if e.code == ErrorCode::SwapReverted => Ok(Err(Skip {
            why: reverted,
            text: e.message,
        })),
        Err(e) => Err(e),
    }
}

/// eth_call токена на «latest» напрямую через rpc::call (не call::view: там сбой узла и разбор — один код
/// BadResponse). Принимает: адрес, вызов, виды причин. Возвращает и ошибки — как token_answer.
pub async fn token_read<C: SolCall>(
    ctx: &Ctx,
    to: Address,
    c: &C,
    reverted: &'static str,
    not_abi: &'static str,
) -> GatewayResult<Result<C::Return, Skip>> {
    let input = Bytes::from(c.abi_encode());
    let answer = rpc::call(
        ctx,
        "eth_call",
        json!([{ "to": to, "input": input }, "latest"]),
    )
    .await;
    token_answer::<C>(answer, reverted, not_abi)
}

/// decimals токена для all: из кэша Tokens или из контракта (прочитанное — в кэш). all читает живой список
/// (venue.rs balances), не копию снимка (решение 239) — у копии decimals берутся только из памяти (Tokens::decimals).
/// Возвращает: число знаков или Skip (DECIMALS). Ошибки: сбой узла — как token_answer.
pub async fn decimals(
    ctx: &Ctx,
    tokens: &Tokens,
    token: Address,
) -> GatewayResult<Result<u8, Skip>> {
    if let Some(d) = tokens.decimals_known(token) {
        return Ok(Ok(d));
    }
    let got = token_read(ctx, token, &IERC20::decimalsCall {}, DECIMALS, DECIMALS).await?;
    if let Ok(d) = got {
        tokens.remember_decimals(token, d);
    }
    Ok(got)
}

/// Баланс токена в монетах для all без dex.multicall3 (одиночный balanceOf, потом decimals). Принимает: окружение,
/// список, токен, владельца. Возвращает: монеты или Skip. Ошибки: сбой узла — ошибка всего чтения.
pub async fn one_of(
    ctx: &Ctx,
    tokens: &Tokens,
    t: &Token,
    owner: Address,
) -> GatewayResult<Result<Decimal, Skip>> {
    let call = IERC20::balanceOfCall { owner };
    match token_read(ctx, t.address, &call, REVERTED, NOT_ABI).await? {
        Ok(units) => coins(ctx, tokens, t, units).await,
        Err(skip) => Ok(Err(skip)),
    }
}

/// Единицы → монеты для all: decimals — decimals выше; не помещается в Decimal — Skip (DECIMALS). Принимает:
/// окружение, список, токен, единицы. Ошибки: сбой узла при чтении decimals.
pub async fn coins(
    ctx: &Ctx,
    tokens: &Tokens,
    t: &Token,
    units: U256,
) -> GatewayResult<Result<Decimal, Skip>> {
    Ok(decimals(ctx, tokens, t.address).await?.and_then(|d| {
        num::to_decimal(units, d).ok_or_else(|| Skip {
            why: DECIMALS,
            text: format!("Баланс {} ({units}) не помещается в Decimal", t.ticker),
        })
    }))
}

/// Значение токена или пропуск с записью note. Принимает: окружение, тикер, адрес, итог. Возвращает: Some / None.
/// Ошибок нет.
pub async fn keep<T>(ctx: &Ctx, ticker: &str, token: Address, r: Result<T, Skip>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(skip) => {
            note(ctx, ticker, token, &skip).await;
            None
        }
    }
}

/// (площадка DEX, токен, вид причины), о которых журнал уже знает за этот запуск.
type Noted = (&'static str, Address, &'static str);
static NOTED: Mutex<Option<HashSet<Noted>>> = Mutex::new(None);

/// Запись журнала dex.balances о пропуске токена — одна на (площадка, токен, вид причины) за запуск. Ошибок нет.
pub async fn note(ctx: &Ctx, ticker: &str, token: Address, skip: &Skip) {
    let first = NOTED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert((ctx.place.id, token, skip.why));
    if first {
        let text = format!(
            "Баланс {ticker} ({token}) пропущен — {}: {}. Остальные балансы кошелька показаны; запись одна за запуск",
            skip.why, skip.text
        );
        ctx.log(Level::Warn, "dex.balances", text, None).await;
    }
}
