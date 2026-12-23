//! Файл: venues/bsc_dex/allow/read.rs
//! Что делает: решение 586 — список выданных разрешений кошелька: остатки пар (allow/pairs.rs) на голове пачкой
//! Multicall3 — ERC-20 allowance(кошелёк, получатель), внутри Permit2 — allowance(кошелёк, монета, получатель) (сумма,
//! срок). В список — только остаток > 0; пары без ответа (откат, не ABI) считаются и показываются числом, а не молча.
//! Все пачки — на одном номере блока (голова eth_blockNumber), частями не больше dex.load_batch, одна за другой.
//! Кто вызывает: venue_allow.rs. От чего зависит: allow/{pairs, spenders, used, hold, supply}.rs, node/{multicall, call,
//! rpc, abi}.rs.
//! Настройки: dex.multicall3, dex.load_batch [площадка DEX] — обязательны для списка.
//!
//! ERC-20 allowance — https://eips.ethereum.org/EIPS/eip-20 ; Permit2 allowance(user, token, spender) → (uint160 amount,
//! uint48 expiration, uint48 nonce) и lockdown(TokenSpenderPair[]) —
//! https://github.com/Uniswap/permit2/blob/cc56ad0f3439c502c246fc5cfcc3db92bb8b7219/src/interfaces/IAllowanceTransfer.sol
//! (Permit2 PancakeSwap — тот же интерфейс, wallet/approve.rs); Multicall3 aggregate3 — https://github.com/mds1/multicall3 .

use alloy::sol_types::SolCall;
use alloy_primitives::aliases::U160;
use alloy_primitives::{Address, Bytes, U64, U256};
use serde_json::json;

use crate::gateway::allowances::{AllowanceKind, AllowanceList, AllowanceRow, AllowanceUse, OpenDeals};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::node::{call, multicall, rpc};
use super::super::pools::registry::Registry;
use super::super::tokens::Tokens;
use super::pairs::{self, Pair};
use super::spenders;
use super::used::Used;
use super::{hold, past, supply};

alloy::sol! {
    interface IPermit2Lock {
        struct TokenSpenderPair { address token; address spender; }
        function allowance(address user, address token, address spender) external view returns (uint160 amount, uint48 expiration, uint48 nonce);
        function lockdown(TokenSpenderPair[] calldata approvals) external;
    }
}

/// Вызов чтения остатка пары (адрес, данные). Ошибок нет.
pub fn call_of(owner: Address, token: Address, spender: Address, via: Option<Address>) -> (Address, Bytes) {
    match via {
        Some(via) => {
            let c = IPermit2Lock::allowanceCall { user: owner, token, spender };
            (via, Bytes::from(c.abi_encode()))
        }
        None => (token, Bytes::from(IERC20::allowanceCall { owner, spender }.abi_encode())),
    }
}

/// Остаток из ответа пары: (сумма, максимум типа ли, срок Permit2). None — откат или ответ не по ABI.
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

/// Вызовы одним блоком (части по dex.load_batch). Ошибки: NotConfigured — нет dex.multicall3 или dex.load_batch; узел.
pub async fn batch(ctx: &Ctx, calls: &[(Address, Bytes)], block: u64) -> GatewayResult<Vec<Result<Bytes, String>>> {
    let need = |name: &str| ctx.not_set(name, format!("экран «Разрешения»: остатки читаются пачками Multicall3 — задайте {name}"));
    let mc = multicall::address(ctx).ok_or_else(|| need("dex.multicall3"))?;
    let part = ctx.int("dex.load_batch").ok().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0);
    let part = part.ok_or_else(|| need("dex.load_batch"))?;
    let tag = call::block_tag(block);
    let mut raw = Vec::with_capacity(calls.len());
    for chunk in calls.chunks(part) {
        raw.extend(multicall::aggregate(ctx, mc, chunk, &tag).await?);
    }
    Ok(raw)
}

/// Остатки пар (batch). Ошибки: как batch.
async fn amounts(ctx: &Ctx, owner: Address, pairs: &[Pair], block: u64) -> GatewayResult<Vec<Result<Bytes, String>>> {
    let calls: Vec<(Address, Bytes)> = pairs.iter().map(|p| call_of(owner, p.token, p.spender.addr, p.via)).collect();
    batch(ctx, &calls, block).await
}

/// Что нужно строкам кроме остатков: кого бот использует, незавершённые сделки, прежние исполнители.
pub struct Facts<'a> {
    pub reg: &'a Registry,
    pub tokens: &'a Tokens,
    pub used: Used,
    pub open: OpenDeals,
    pub former: Vec<Address>,
    pub uses: &'a [AllowanceUse],
}

/// Добавляет в список строки с остатком > 0 и счёт пар без ответа. Ошибок нет.
pub fn fill(out: &mut AllowanceList, f: &Facts<'_>, pairs: &[Pair], raw: &[Result<Bytes, String>]) {
    out.checked += pairs.len();
    for (p, r) in pairs.iter().zip(raw) {
        let Some((amount, unlimited, expiration)) = amount_of(p.kind, r) else {
            out.unread += 1;
            continue;
        };
        if amount.is_zero() {
            continue;
        }
        let deal = f.uses.iter().find(|u| u.token == p.token);
        let in_use = f.used.has(f.reg, p.spender.addr, p.via);
        // Прежнее значение настройки видно по роли «(было)»; исполнитель — по истории кошельков.
        let former = f.former.contains(&p.spender.addr) || p.spender.role.ends_with("(было)");
        out.rows.push(AllowanceRow {
            kind: p.kind,
            token: p.token,
            ticker: deal.map(|u| u.ticker.clone()).or_else(|| f.tokens.ticker_of(p.token)),
            spender: p.spender.addr,
            via: p.via,
            role: p.spender.role.clone(),
            amount: amount.to_string(),
            coins: None,
            unlimited,
            supply_unread: false,
            expiration,
            last_used: deal.and_then(|u| u.last),
            in_use,
            hold: (!in_use).then(|| hold::why(&f.open, p.token, former)).flatten(),
        });
    }
}

/// Список экрана (см. шапку). Принимает: окружение, реестр, монеты площадки, кошелёк, монеты сделок, незавершённые
/// сделки, адрес для проверки. Ошибки: NotConfigured, база, узел.
pub async fn list(
    ctx: &Ctx,
    (reg, tokens): (&Registry, &Tokens),
    owner: Address,
    uses: &[AllowanceUse],
    open: OpenDeals,
    check: Option<Address>,
) -> GatewayResult<AllowanceList> {
    let head: U64 = rpc::call(ctx, "eth_blockNumber", json!([])).await?;
    let block = head.to::<u64>();
    let mut out = AllowanceList { block, ..Default::default() };
    let coins = pairs::coins(ctx, tokens, uses);
    let permit2 = spenders::permit2(ctx).await?;
    let past = past::of(ctx).await.map_err(|e| spenders::db(ctx, e))?;
    let former = past.into_iter().map(|p| p.addr).collect();
    let mut facts = Facts { reg, tokens, used: Used::read(ctx)?, open, former, uses };
    if let Some(addr) = check {
        if spenders::former(ctx, addr).await? {
            facts.former.push(addr);
        }
        let pairs = pairs::check(&coins, addr, spenders::label(ctx, addr).await?, &permit2);
        let raw = amounts(ctx, owner, &pairs, block).await?;
        fill(&mut out, &facts, &pairs, &raw);
        supply::read(ctx, &mut out.rows, block).await?;
        return Ok(out);
    }
    let dex = pairs::dex_of(ctx, uses).await?;
    let pairs = pairs::erc20(uses, &coins, &dex, &spenders::executors(ctx).await?);
    let raw = amounts(ctx, owner, &pairs, block).await?;
    fill(&mut out, &facts, &pairs, &raw);
    let funded: Vec<(Address, Address)> =
        out.rows.iter().filter(|r| permit2.contains(&r.spender)).map(|r| (r.token, r.spender)).collect();
    let pairs = pairs::inner(&funded, uses, &coins, &dex);
    let raw = amounts(ctx, owner, &pairs, block).await?;
    fill(&mut out, &facts, &pairs, &raw);
    supply::read(ctx, &mut out.rows, block).await?;
    Ok(out)
}
