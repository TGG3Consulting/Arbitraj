//! Ключи рынков launchpad из Initialize и настроек. Полное совпадение пяти ABI-полей
//! определяет PoolId. Разрешённый хук и его текущие зависимости сверяет launch_market.
use super::{
    abi_check::IPositionManagerKeys,
    families::Family,
    family_variant::Variant,
    key::{PoolKey, UniswapPoolKeyData},
};
use crate::{
    gateway::errors::{ErrorCode, GatewayError, GatewayResult},
    venues::bsc_dex::ctx::Ctx,
};
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, keccak256};
use std::{collections::HashSet, sync::{LazyLock, Mutex, PoisonError}};

pub(super) fn invalid(ctx: &Ctx) -> GatewayError {
    ctx.err(
        ErrorCode::QuoteMismatch,
        "Launchpad: ключ, актив, контракт или роль не подтверждены на блоке",
    )
}

/// Причина: ключ закреплённого крючка не той формы, что у вида (launch_keys.rs shape). Ошибок нет.
fn misshaped(ctx: &Ctx, f: &Family) -> GatewayError {
    ctx.err(ErrorCode::QuoteMismatch, format!("{}: ключ пула закреплённого крючка не той формы, что у вида {:?} (флаги адреса крючка, комиссия, шаг тика, валюта) — крючок перевыпущен?", f.id, f.variant))
}

/// О чём уже сказано в журнале: (площадка, id DEX, крючок) с ключом не той формы — observed.
static TOLD: LazyLock<Mutex<HashSet<(String, String, Address)>>> = LazyLock::new(Default::default);

#[derive(Clone)]
pub(super) struct Role {
    pub kind: String,
    pub address: Address,
    pub hash: B256,
}

pub(super) fn roles(ctx: &Ctx, f: &Family) -> GatewayResult<Vec<Role>> {
    let mut out = Vec::new();
    for text in ctx.dex_list("dex.launch_roles", f.id)? {
        let mut parts = text.split('@');
        let kind = parts.next().ok_or_else(|| invalid(ctx))?;
        let addr = parts
            .next()
            .and_then(|s| s.parse::<Address>().ok())
            .ok_or_else(|| invalid(ctx))?;
        let hash = parts
            .next()
            .and_then(|s| s.parse::<B256>().ok())
            .ok_or_else(|| invalid(ctx))?;
        if !matches!(
            kind,
            "inspector" | "adapter" | "component" | "hook" | "after_hook" | "factory" | "escrow" | "registry" | "airlock"
        ) || parts.next().is_some()
            || addr.is_zero()
            || hash.is_zero()
            || hash == keccak256([])
            || out.iter().any(|r: &Role| r.address == addr)
        {
            return Err(invalid(ctx));
        }
        out.push(Role {
            kind: kind.to_owned(),
            address: addr,
            hash,
        });
    }
    Ok(out)
}

fn shape(f: &Family, key: &PoolKey) -> bool {
    let PoolKey::Uniswap(k) = key else {
        return false;
    };
    k.currency0 < k.currency1
        && !k.hooks.is_zero()
        && match f.variant {
            // Hooks 0x3a80: beforeInitialize, afterInitialize, beforeAddLiquidity,
            // beforeRemoveLiquidity, beforeSwap. afterSwap и все возвраты delta выключены.
            // https://sourcify.dev/server/v2/contract/8453/0x128bedebaa9304db74726efba848a98e7fb53a80?fields=sources
            Variant::LaunchUmia => !k.currency0.is_zero() && (1..1_000_000).contains(&k.fee)
                && k.tick_spacing.as_i32() > 0 && (u16::from_be_bytes([k.hooks[18],k.hooks[19]]) & 0x3fff) == 0x3a80,
            v if v.basestonk() => super::basestonk::matches_key(k),
            Variant::Angstrom => !k.currency0.is_zero() && k.fee == 0x800000 && k.tick_spacing.as_i32() > 0,
            Variant::LaunchDoppler => k.fee == 0x800000 && k.tick_spacing.as_i32() == 200,
            Variant::LaunchIndex | Variant::LaunchBaseline => k.fee == 0 && k.tick_spacing.as_i32() == 1,
            Variant::LaunchO1Wrapped => k.currency0.is_zero() && k.fee == 0 && k.tick_spacing.as_i32() == 200,
            Variant::LaunchO1 => k.fee == 0 && k.tick_spacing.as_i32() == 200,
            // Решение 585 ч. 4: Alphix — флаги адреса крючка 0x20c0 (beforeInitialize, beforeSwap, afterSwap, без
            // ReturnsDelta; адрес 0x5e645c3d…e0c0 у Arbitrum). Нативный ETH (currency0 = 0) — до записи R1 (Г6) не берётся.
            Variant::Alphix => !k.currency0.is_zero() && k.tick_spacing.as_i32() > 0
                && (u16::from_be_bytes([k.hooks[18],k.hooks[19]]) & 0x3fff) == 0x20c0,
            _ => false,
        }
}

/// Полный ABI PoolKey из профиля, проверенный по форме этой семьи.
pub(super) fn decode(f: &Family, raw: &[u8]) -> Option<PoolKey> {
    if raw.len() != 160 {
        return None;
    }
    let k = IPositionManagerKeys::poolKeysCall::abi_decode_returns_validate(raw).ok()?;
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: k.currency0,
        currency1: k.currency1,
        fee: k.fee.to(),
        tick_spacing: k.tickSpacing,
        hooks: k.hooks,
    });
    shape(f, &key).then_some(key)
}

pub(super) fn configured(ctx: &Ctx, f: &Family, id: B256) -> GatewayResult<PoolKey> {
    let mut selected = None;
    for s in ctx.dex_list("dex.launch_pool_keys", f.id)? {
        let raw: Bytes = s.parse().map_err(|_| invalid(ctx))?;
        if keccak256(&raw) != id {
            continue;
        }
        if selected.is_some() {
            return Err(invalid(ctx));
        }
        selected = Some(decode(f, &raw).ok_or_else(|| misshaped(ctx, f))?);
    }
    selected
        .or_else(|| super::deli_keys::preimage(id).filter(|k| shape(f, k)))
        .ok_or_else(|| invalid(ctx))
}

pub(super) fn observed(
    ctx: &Ctx,
    f: &Family,
    manager: Address,
    k: &PoolKey,
) -> GatewayResult<bool> {
    if manager != ctx.dex_addr("dex.pool_manager", f.id)?
        || !roles(ctx, f)?
            .iter()
            .any(|r| r.kind == "hook" && r.address == k.hooks())
    {
        return Ok(false);
    }
    // Критика реализации 585 ч. 4 (п. 6): закреплённый крючок с другой формой ключа (например, перевыпуск Alphix с
    // другими флагами) — не молча: причина в журнал. Один раз на площадку, DEX и крючок (М3 перепроверки): сюда идёт
    // каждый Initialize хвоста и истории (discover_v4.rs), у launch_* чужая форма — обычное дело.
    if !shape(f, k) {
        let key = (ctx.venue().0, f.id.to_string(), k.hooks());
        if TOLD.lock().unwrap_or_else(PoisonError::into_inner).insert(key) {
            let (c, why) = (ctx.clone(), format!("{} Крючок {:#x}", misshaped(ctx, f).message, k.hooks()));
            tokio::spawn(async move { c.log(crate::storage::journal::Level::Warn, "dex.pool", why, None).await });
        }
        return Ok(false);
    }
    super::deli_keys::remember(ctx, k.clone())?;
    Ok(true)
}
