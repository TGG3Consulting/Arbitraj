//! Файл: venues/bsc_dex/wallet/approve.rs
//! Что делает: разрешения на списание токена для обмена через Universal Router: ERC-20 approve → Permit2 своей
//! DEX и Permit2.approve(токен, Universal Router, сумма, срок). Читает текущие разрешения и возвращает только те
//! вызовы, которых не хватает. Сумма — на сделку или «без ограничения» (dex.approve_unlimited).
//! Форк (решения 59, 82, фаза 80.9b): classic V2 Router списывает по ОБЫЧНОМУ ERC-20 allowance — fork_all/fork_missing
//! дают прямой approve(router, сумма) БЕЗ Permit2.
//! Разрешения исполнителя ArbExecutor (решение 122, часть X) — wallet/approve_executor.rs (тот же прямой approve).
//! Кто вызывает: exec/plan.rs, exec/executor/{trade, dry}.rs; котировка — через wallet/allow_cache.rs (read, lacking, erc20).
//! От чего зависит: node/call.rs, node/abi.rs, ctx.rs.
//! Настройки: dex.approve_unlimited, dex.permit2_expiration_s [bsc_dex].
//!
//! Источники: Permit2 — allowance(user, token, spender) → (uint160 amount, uint48 expiration, uint48 nonce),
//! approve(token, spender, uint160 amount, uint48 expiration), uint160.max — без ограничения:
//! https://github.com/Uniswap/permit2/blob/cc56ad0f3439c502c246fc5cfcc3db92bb8b7219/src/interfaces/IAllowanceTransfer.sol#L111-L123
//! (Permit2 PancakeSwap — тот же интерфейс); порядок для бота «approve на Permit2, затем permit2.approve на UR» —
//! developer.pancakeswap.finance, Infinity «Perform a swap» (research/flow/bsc_v4.md, раздел 7). ERC-20 — EIP-20.

use alloy::sol_types::SolCall;
use alloy_primitives::aliases::{U48, U160};
use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::node::call;

alloy::sol! {
    interface IPermit2 {
        function allowance(address user, address token, address spender) external view returns (uint160 amount, uint48 expiration, uint48 nonce);
        function approve(address token, address spender, uint160 amount, uint48 expiration) external;
    }
}

/// Вызов, который надо отправить (адрес контракта и данные).
pub type Approval = (Address, Bytes);

/// Текущие разрешения кошелька: ERC-20 allowance(кошелёк, Permit2), Permit2 allowance(кошелёк, токен, UR) — сумма и срок.
#[derive(Debug, Clone, Copy)]
pub struct Read {
    pub erc20: U256,
    pub permit2: U256,
    pub expiration: u64,
}

/// Читает разрешения с узла. Принимает: токен, кошелёк, Permit2, Universal Router. Ошибки: узел.
pub async fn read(
    ctx: &Ctx,
    token: Address,
    wallet: Address,
    permit2: Address,
    ur: Address,
) -> GatewayResult<Read> {
    let spender = permit2;
    let erc20 = call::view(
        ctx,
        token,
        &IERC20::allowanceCall {
            owner: wallet,
            spender,
        },
        "latest",
    )
    .await?;
    let user = wallet;
    let p = call::view(
        ctx,
        permit2,
        &IPermit2::allowanceCall {
            user,
            token,
            spender: ur,
        },
        "latest",
    )
    .await?;
    Ok(Read {
        erc20,
        permit2: U256::from(p.amount),
        expiration: p.expiration.to::<u64>(),
    })
}

/// Профиль ERC20 → Permit2 → роутер на одном каноническом блоке измерения кошелька.
pub(in crate::venues::bsc_dex) async fn at_block(ctx:&Ctx, token:Address, owner:Address, permit:Address, router:Address,
    amount:U256, h:super::super::quote::white_state::Head) -> GatewayResult<Vec<Approval>> {
    let at=h.selector();
    let (erc20, p) = tokio::try_join!(
        call::canonical(
            ctx,
            &at,
            token,
            IERC20::allowanceCall {
                owner,
                spender: permit
            }
        ),
        call::canonical(
            ctx,
            &at,
            permit,
            IPermit2::allowanceCall {
                user: owner,
                token,
                spender: router
            }
        )
    )?;
    let r = Read {
        erc20,
        permit2: U256::from(p.amount),
        expiration: p.expiration.to(),
    };
    lacking(
        ctx,
        &r,
        (token, permit, router),
        amount,
        h.timestamp.to(),
    )
}

/// Каких разрешений не хватает для списания amount токена Universal Router'ом через Permit2 (читает с узла).
/// Принимает: токен, кошелёк, Permit2, Universal Router, сумму, время блока (секунды).
/// Возвращает: вызовы по порядку (пусто — хватает). Ошибки: NotConfigured (настройки), узел.
pub async fn missing(
    ctx: &Ctx,
    token: Address,
    wallet: Address,
    permit2: Address,
    ur: Address,
    amount: U256,
    now: u64,
) -> GatewayResult<Vec<Approval>> {
    let r = read(ctx, token, wallet, permit2, ur).await?;
    lacking(ctx, &r, (token, permit2, ur), amount, now)
}

/// Каких разрешений не хватает при прочитанных `r`; заранее — и истекающих до продажи (approve_ahead.rs). Принимает: разрешения, (токен, Permit2, UR), сумму, время блока.
/// Ошибки: NotConfigured (настройки), BadResponse (см. permit2_approve).
pub fn lacking(
    ctx: &Ctx,
    r: &Read,
    (token, permit2, ur): (Address, Address, Address),
    amount: U256,
    now: u64,
) -> GatewayResult<Vec<Approval>> {
    let unlimited = ctx.flag("dex.approve_unlimited")?;
    let expiration = now + ctx.int("dex.permit2_expiration_s")?;
    let mut out = Vec::new();
    if r.erc20 < amount {
        out.extend(erc20_changes(
            ctx,
            token,
            permit2,
            Some(r.erc20),
            amount,
            unlimited,
        )?);
    }
    let short = r.permit2 < amount || r.expiration <= now;
    let ahead = || super::approve_ahead::renew(r, now, unlimited, expiration);
    if let Some(sum) = if short { Some(amount) } else { ahead() } {
        out.push(permit2_approve(ctx, token, permit2, ur, sum, unlimited, expiration)?);
    }
    Ok(out)
}

/// Все разрешения сразу (для пробного обмена в симуляции). Ошибки: NotConfigured, BadResponse (см. permit2_approve).
pub fn all(
    ctx: &Ctx,
    token: Address,
    permit2: Address,
    ur: Address,
    amount: U256,
    now: u64,
) -> GatewayResult<Vec<Approval>> {
    let unlimited = ctx.flag("dex.approve_unlimited")?;
    let expiration = now + ctx.int("dex.permit2_expiration_s")?;
    let mut out = erc20_changes(ctx, token, permit2, None, amount, unlimited)?;
    out.push(permit2_approve(
        ctx, token, permit2, ur, amount, unlimited, expiration,
    )?);
    Ok(out)
}

/// Все разрешения форка сразу (для сборки/симуляции, без узла): прямой ERC-20 approve(router, сумма/∞) — БЕЗ Permit2
/// (classic V2 Router списывает по ERC-20 allowance, решения 59, 82). Ошибки: NotConfigured (dex.approve_unlimited).
pub fn fork_all(
    ctx: &Ctx,
    token: Address,
    router: Address,
    amount: U256,
) -> GatewayResult<Vec<Approval>> {
    let unlimited = ctx.flag("dex.approve_unlimited")?;
    erc20_changes(ctx, token, router, None, amount, unlimited)
}

/// Каких разрешений форка не хватает для списания `amount` токена роутером форка (читает ERC-20 allowance(кошелёк,
/// роутер) с узла). Пусто — хватает. Принимает: токен, кошелёк, роутер форка, сумму. Ошибки: NotConfigured, узел.
pub async fn fork_missing(
    ctx: &Ctx,
    token: Address,
    wallet: Address,
    router: Address,
    amount: U256,
) -> GatewayResult<Vec<Approval>> {
    let have: U256 = call::view(
        ctx,
        token,
        &IERC20::allowanceCall {
            owner: wallet,
            spender: router,
        },
        "latest",
    )
    .await?;
    fork_known(ctx, token, router, have, amount)
}

/// Для обновляемого SSP разрешение ограничено бюджетом именно этого поручения.
pub(in crate::venues::bsc_dex) fn fork_exact(ctx:&Ctx,token:Address,target:Address,have:Option<U256>,amount:U256)->GatewayResult<Vec<Approval>>{
    if have==Some(amount){return Ok(Vec::new())}
    erc20_changes(ctx,token,target,have,amount,false)
}

/// Те же разрешения при известном allowance зафиксированного блока.
pub(in crate::venues::bsc_dex) fn fork_known(
    ctx: &Ctx,
    token: Address,
    router: Address,
    have: U256,
    amount: U256,
) -> GatewayResult<Vec<Approval>> {
    if have >= amount {
        return Ok(Vec::new());
    }
    erc20_changes(
        ctx,
        token,
        router,
        Some(have),
        amount,
        ctx.flag("dex.approve_unlimited")?,
    )
}

/// При симуляции без текущего allowance включаем обе операции в стоимость и в
/// последовательность вызовов. При отправке после сброса и при повторе читаем
/// фактический allowance: подтверждённый сброс повторно не отправляется.
fn erc20_changes(
    ctx: &Ctx,
    token: Address,
    spender: Address,
    current: Option<U256>,
    amount: U256,
    unlimited: bool,
) -> GatewayResult<Vec<Approval>> {
    let reset = if current == Some(U256::ZERO) {
        false
    } else {
        match ctx.settings.addresses("dex.approve_reset_tokens", ctx.at()) {
            Ok(tokens) => tokens.contains(&token),
            Err(e) if e.code == ErrorCode::NotConfigured => false,
            Err(e) => return Err(ctx.tag(e)),
        }
    };
    let value = if unlimited { U256::MAX } else { amount };
    let mut out = Vec::with_capacity(if reset { 2 } else { 1 });
    if reset && !value.is_zero() {
        out.push(erc20_approve(token, spender, U256::ZERO));
    }
    out.push(erc20_approve(token, spender, value));
    Ok(out)
}

/// ERC-20 approve. Ошибок нет.
fn erc20_approve(token: Address, spender: Address, value: U256) -> Approval {
    (
        token,
        Bytes::from(IERC20::approveCall { spender, value }.abi_encode()),
    )
}

/// Permit2.approve: «без ограничения» (dex.approve_unlimited) — uint160.max, иначе ровно сумма сделки.
/// Ошибки: BadResponse — сумма больше uint160 (разрешение молча не расширяется до максимума);
/// NotConfigured — срок (время блока + dex.permit2_expiration_s) больше uint48.
fn permit2_approve(
    ctx: &Ctx,
    token: Address,
    permit2: Address,
    ur: Address,
    amount: U256,
    unlimited: bool,
    expiration: u64,
) -> GatewayResult<Approval> {
    let amount = if unlimited {
        U160::MAX
    } else {
        U160::checked_from_limbs_slice(amount.as_limbs()).ok_or_else(|| {
            ctx.err(
                ErrorCode::BadResponse,
                format!("Сумма разрешения {amount} больше uint160 Permit2"),
            )
        })?
    };
    let exp = U48::try_from(expiration).map_err(|_| {
        ctx.not_set(
            "dex.permit2_expiration_s",
            format!("Срок Permit2 {expiration} больше uint48 — проверьте dex.permit2_expiration_s"),
        )
    })?;
    let data = IPermit2::approveCall {
        token,
        spender: ur,
        amount,
        expiration: exp,
    }
    .abi_encode();
    Ok((permit2, Bytes::from(data)))
}
