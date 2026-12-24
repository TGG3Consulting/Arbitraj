//! Файл: venues/bsc_dex/pools/universe_meta.rs
//! Что делает: суд С-8-1 (Н1 review-8) — тикер токена вселенной DEX ↔ DEX из факта: ERC-20 symbol() читается ТЕМ ЖЕ
//! Multicall3, что decimals() токенов вселенной (pools/universe_screen.rs — пачка предотбора; для токенов кругов
//! прохода, которых предотбор не видел, — names, одна пачка на проход только по безымянным), и запоминается в Tokens
//! вселенной (tokens_universe.rs learn — имя получает только безымянный). symbol() нет, ответ не строка (у части старых токенов —
//! bytes32), пустой или с управляющими знаками — короткий адрес (core/coin_key.rs short). Тикер, совпадающий с
//! расчётной монетой площадки (venue.quote_asset), чужому адресу не даётся (короткий адрес): Tokens::usdt ищет якорь по
//! тикеру — подделка «USDT» якорем не станет. Безымянный — токена нет в списке или его тикер — полный адрес (так
//! universe_attach.rs записывает токены подключённых пулов).
//! Кто вызывает: pools/universe_screen.rs (calls, take), quote/cycle_scan_uni.rs (names); тесты (ticker на записи).
//! От чего зависит: pools/universe_enum.rs (aggregate), tokens.rs, tokens_universe.rs, core/coin_key.rs (short), ctx.rs.
//! Настройки: dex.multicall3, venue.quote_asset [bsc_dex].
//!
//! ERC-20 decimals / symbol — https://eips.ethereum.org/EIPS/eip-20 .

use std::collections::HashSet;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes};

use crate::core::types::Asset;

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::universe_enum::{Answer, aggregate};

alloy::sol! {
    interface IUniMeta {
        function decimals() external view returns (uint8);
        function symbol() external view returns (string);
    }
}

/// Безымянный токен (см. шапку). Ошибок нет.
pub fn unnamed(tokens: &Tokens, t: Address) -> bool {
    tokens.ticker_of(t).is_none_or(|x| x == format!("{t:#x}"))
}

/// Вызовы пачки: decimals() у `unknown`, затем symbol() у `nameless`. Ошибок нет.
pub fn calls(unknown: &[Address], nameless: &[Address]) -> Vec<(Address, Bytes)> {
    let d = Bytes::from(IUniMeta::decimalsCall {}.abi_encode());
    let s = Bytes::from(IUniMeta::symbolCall {}.abi_encode());
    let mut v: Vec<(Address, Bytes)> = unknown.iter().map(|t| (*t, d.clone())).collect();
    v.extend(nameless.iter().map(|t| (*t, s.clone())));
    v
}

/// Тикер по ответу symbol() (см. шапку). Принимает: окружение (venue.quote_asset), токен, ответ. Ошибок нет.
pub fn ticker(ctx: &Ctx, t: Address, raw: Option<&Bytes>) -> String {
    let quote = ctx.text("venue.quote_asset").ok();
    raw.and_then(|b| IUniMeta::symbolCall::abi_decode_returns(b).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control) && quote.as_deref() != Some(s.as_str()))
        .unwrap_or_else(|| crate::core::coin_key::short(&t))
}

/// Что делает: разбор ответов пачки `calls` (decimals — в Tokens, тикеры — Tokens learn). Принимает: окружение, токены,
/// списки, ответы (начало пачки). Возвращает: сколько ответов разобрано. Ошибок нет.
pub fn take(ctx: &Ctx, tokens: &Tokens, (unknown, nameless): (&[Address], &[Address]), got: &[Answer]) -> usize {
    for (t, a) in unknown.iter().zip(got) {
        if let Some(d) = a.as_ref().ok().and_then(|b| IUniMeta::decimalsCall::abi_decode_returns(b).ok()) {
            tokens.remember_decimals(*t, d);
        }
    }
    let rest = got.get(unknown.len()..).unwrap_or_default();
    let assets: Vec<Asset> = nameless
        .iter()
        .zip(rest)
        .map(|(t, a)| Asset { chain: None, ticker: ticker(ctx, *t, a.as_ref().ok()), contract: Some(*t) })
        .collect();
    if !assets.is_empty() {
        tokens.learn(&assets);
    }
    unknown.len() + nameless.len()
}

/// Что делает: тикеры безымянных токенов `list` одной пачкой Multicall3 (проход кругов). Ошибок нет: сбой пачки — тикер
/// остаётся прежним (адрес), до следующего прохода.
pub async fn names(ctx: &Ctx, tokens: &Tokens, list: impl IntoIterator<Item = Address>) {
    let nameless: Vec<Address> =
        list.into_iter().collect::<HashSet<_>>().into_iter().filter(|t| unnamed(tokens, *t)).collect();
    let Ok(mc) = ctx.addr("dex.multicall3") else { return };
    if nameless.is_empty() {
        return;
    }
    if let Ok(got) = aggregate(ctx, mc, &calls(&[], &nameless)).await {
        take(ctx, tokens, (&[], &nameless), &got);
    }
}
