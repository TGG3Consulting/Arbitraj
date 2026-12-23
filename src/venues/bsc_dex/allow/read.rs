//! Файл: venues/bsc_dex/allow/read.rs
//! Что делает: решение 586 — список выданных разрешений кошелька: пары (монета, получатель) из сделок бота и
//! получателей-кандидатов (allow/spenders.rs), остаток на голове пачкой Multicall3: ERC-20 allowance(кошелёк, получатель),
//! у Permit2 с ненулевым остатком — и Permit2.allowance(кошелёк, монета, UR) (сумма, срок). В список — только остаток > 0.
//! Все пачки — на одном номере блока (голова eth_blockNumber), частями не больше dex.load_batch.
//! Кто вызывает: venue_allow.rs. От чего зависит: allow/spenders.rs, node/{multicall, call, rpc, abi}.rs.
//! Настройки: dex.multicall3 (обязательна для списка), dex.load_batch [площадка DEX].
//!
//! ERC-20 allowance — https://eips.ethereum.org/EIPS/eip-20 ; Permit2 allowance(user, token, spender) → (uint160 amount,
//! uint48 expiration, uint48 nonce) и lockdown(TokenSpenderPair[]) —
//! https://github.com/Uniswap/permit2/blob/cc56ad0f3439c502c246fc5cfcc3db92bb8b7219/src/interfaces/IAllowanceTransfer.sol
//! (Permit2 PancakeSwap — тот же интерфейс, wallet/approve.rs); Multicall3 aggregate3 — https://github.com/mds1/multicall3 .

use alloy::sol_types::SolCall;
use alloy_primitives::aliases::U160;
use alloy_primitives::{Address, Bytes, U64, U256};
use serde_json::json;

use crate::gateway::allowances::{AllowanceKind, AllowanceRow, AllowanceUse};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::node::{call, multicall, rpc};
use super::super::pools::registry::Registry;
use super::spenders::{self, Spender};

alloy::sol! {
    interface IPermit2Lock {
        struct TokenSpenderPair { address token; address spender; }
        function allowance(address user, address token, address spender) external view returns (uint160 amount, uint48 expiration, uint48 nonce);
        function lockdown(TokenSpenderPair[] calldata approvals) external;
    }
}

/// Пара чтения: вид, монета, получатель, Permit2 (у вида permit2), откуда получатель.
#[derive(Debug, Clone)]
pub struct Pair {
    pub kind: AllowanceKind,
    pub token: Address,
    pub spender: Spender,
    pub via: Option<Address>,
}

/// Вызов чтения остатка пары (адрес, данные). Ошибок нет.
pub fn call_of(owner: Address, p: &Pair) -> (Address, Bytes) {
    match (p.kind, p.via) {
        (AllowanceKind::Permit2, Some(via)) => {
            let c = IPermit2Lock::allowanceCall { user: owner, token: p.token, spender: p.spender.addr };
            (via, Bytes::from(c.abi_encode()))
        }
        _ => (p.token, Bytes::from(IERC20::allowanceCall { owner, spender: p.spender.addr }.abi_encode())),
    }
}

/// Остаток из ответа пары: (сумма, максимум типа ли, срок Permit2). None — откат или ответ не по ABI (пара пропускается).
pub fn amount_of(kind: AllowanceKind, raw: &Result<Bytes, String>) -> Option<(U256, bool, Option<u64>)> {
    let bytes = raw.as_ref().ok()?;
    match kind {
        AllowanceKind::Erc20 => call::decode::<IERC20::allowanceCall>(bytes).ok().map(|a| (a, a == U256::MAX, None)),
        AllowanceKind::Permit2 => call::decode::<IPermit2Lock::allowanceCall>(bytes).ok().map(|r| {
            let amount = U256::from(r.amount);
            (amount, r.amount == U160::MAX, Some(r.expiration.to::<u64>()))
        }),
    }
}

/// Пары ERC-20: монеты сделок (и расчётная монета) × получатели их DEX, пулы маршрутов монеты. Ошибок нет.
pub async fn erc20_pairs(ctx: &Ctx, uses: &[AllowanceUse], quote: Option<Address>) -> (Vec<Pair>, Vec<Spender>) {
    let mut dex: Vec<String> = uses.iter().flat_map(|u| u.dex.iter().cloned()).collect();
    dex.sort();
    dex.dedup();
    let (direct, inner) = spenders::of(ctx, &dex).await;
    let mut out: Vec<Pair> = Vec::new();
    let mut add = |token: Address, s: &Spender| {
        if !out.iter().any(|p| p.token == token && p.spender.addr == s.addr) {
            out.push(Pair { kind: AllowanceKind::Erc20, token, spender: s.clone(), via: None });
        }
    };
    for u in uses {
        let pools = u.pools.iter().map(|a| Spender { addr: *a, role: "пул маршрута".into(), permit2: false });
        let mine: Vec<Spender> = direct.iter().cloned().chain(pools).collect();
        for s in &mine {
            add(u.token, s);
            if let Some(q) = quote {
                add(q, s);
            }
        }
    }
    (out, inner)
}

/// Остатки пар одним блоком (части по dex.load_batch). Ошибки: NotConfigured — нет dex.multicall3; узел.
pub async fn amounts(ctx: &Ctx, owner: Address, pairs: &[Pair], block: u64) -> GatewayResult<Vec<Result<Bytes, String>>> {
    let mc = multicall::address(ctx).ok_or_else(|| {
        ctx.not_set("dex.multicall3", "экран «Разрешения»: остатки читаются пачкой Multicall3 — задайте dex.multicall3")
    })?;
    let calls: Vec<(Address, Bytes)> = pairs.iter().map(|p| call_of(owner, p)).collect();
    let part = match ctx.int("dex.load_batch") {
        Ok(n) if n > 0 => n as usize,
        _ => calls.len().max(1),
    };
    let tag = call::block_tag(block);
    let mut raw = Vec::with_capacity(calls.len());
    for chunk in calls.chunks(part) {
        raw.extend(multicall::aggregate(ctx, mc, chunk, &tag).await?);
    }
    Ok(raw)
}

/// Строки экрана из ответов: только остаток > 0; «используется сейчас» — spenders::in_use. Ошибок нет.
pub fn rows(ctx: &Ctx, reg: &Registry, uses: &[AllowanceUse], pairs: &[Pair], raw: &[Result<Bytes, String>], block: u64) -> Vec<AllowanceRow> {
    let mut out = Vec::new();
    for (p, r) in pairs.iter().zip(raw) {
        let Some((amount, unlimited, expiration)) = amount_of(p.kind, r).filter(|(a, ..)| !a.is_zero()) else {
            continue;
        };
        let used = uses.iter().filter(|u| u.token == p.token);
        out.push(AllowanceRow {
            kind: p.kind,
            token: p.token,
            ticker: used.clone().map(|u| u.ticker.clone()).find(|t| !t.is_empty()),
            spender: p.spender.addr,
            via: p.via,
            role: p.spender.role.clone(),
            amount: amount.to_string(),
            unlimited,
            expiration,
            last_used: used.filter_map(|u| u.last).max(),
            in_use: spenders::in_use(ctx, reg, p.spender.addr, p.kind == AllowanceKind::Permit2),
            block,
        });
    }
    out
}

/// Список: ERC-20 пары, затем внутри Permit2 с ненулевым остатком — получатели UR. Ошибки: как amounts.
pub async fn list(ctx: &Ctx, reg: &Registry, owner: Address, uses: &[AllowanceUse], quote: Option<Address>) -> GatewayResult<Vec<AllowanceRow>> {
    let head: U64 = rpc::call(ctx, "eth_blockNumber", json!([])).await?;
    let block = head.to::<u64>();
    let (pairs, inner) = erc20_pairs(ctx, uses, quote).await;
    let raw = amounts(ctx, owner, &pairs, block).await?;
    let mut out = rows(ctx, reg, uses, &pairs, &raw, block);
    let permit2: Vec<Pair> = out
        .iter()
        .filter(|r| pairs.iter().any(|p| p.spender.addr == r.spender && p.spender.permit2))
        .flat_map(|r| inner.iter().map(move |s| Pair { kind: AllowanceKind::Permit2, token: r.token, spender: s.clone(), via: Some(r.spender) }))
        .collect();
    if !permit2.is_empty() {
        let raw = amounts(ctx, owner, &permit2, block).await?;
        out.extend(rows(ctx, reg, uses, &permit2, &raw, block));
    }
    Ok(out)
}
