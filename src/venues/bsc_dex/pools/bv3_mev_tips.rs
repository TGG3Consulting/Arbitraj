//! Файл: venues/bsc_dex/pools/bv3_mev_tips.rs
//! Что делает: чаевые, которые увидит крючок MEV Capture пула Balancer V3 (MevCaptureHook.sol L353-L355: чаевые =
//! tx.gasprice − block.basefee), по модели газа сети площадки (dex.gas_mode):
//! - eip1559_l1 (Arbitrum) — как раньше: ArbOS не собирает чаевые — 0, собирает — котировки нет; для этого в пачку
//!   чтения добавляются ArbSys.arbOSVersion и ArbOwnerPublic.getCollectTips (load_balancer_v3_hook_read.rs);
//! - ethereum_eip1559 (Ethereum) и op_stack_eip1559 (Base) — тип 2 оплачивает приоритетную комиссию: чаевые нашей
//!   транзакции = min(maxPriorityFee, maxFee − basefee) ≤ наибольших чаевых режима send.tip_mode (fixed —
//!   send.priority_fee_gwei, profit_share — send.tip_cap_gwei), берётся верхняя оценка — комиссия крючка не занижается
//!   (тот же приём, что у MEV-налога Aero, aero_mev.rs tax);
//! - legacy (BSC) — приоритетной комиссии в модели нет: пул с MEV Capture не котируется, с причиной.
//!
//! Кто вызывает: pools/load_balancer_v3.rs (read).
//! От чего зависит: ctx.rs, send/gas_mode.rs, send/tip_mode.rs, aero_mev.rs (max_tip), load_balancer_v3_fixed.rs.
//! Настройки: dex.gas_mode, dex.arb_sys, dex.arb_owner_public, send.tip_mode, send.priority_fee_gwei,
//! send.tip_cap_gwei [площадка DEX].
//!
//! Источник: balancer-deployments@b55dc2b8 build-info 20250212-v3-mev-capture-hook MevCaptureHook.sol L353-L355;
//! EIP-1559 (https://eips.ethereum.org/EIPS/eip-1559: priority fee = min(max_priority_fee_per_gas,
//! max_fee_per_gas − base_fee_per_gas)).

use alloy_primitives::{Address, U256};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::send::gas_mode::{self, GasMode};
use super::super::send::tip_mode;
use super::aero_mev::max_tip;
use super::balancer_v3_hooks::HookKind;
use super::load_balancer_v3_fixed::Fixed;

/// Подготовка чтения крючка MEV Capture (см. шапку). Принимает: окружение, неизменяемое пула (fx.tips ставится у сетей
/// не Arbitrum). Возвращает: адреса ArbSys / ArbOwnerPublic для пачки (только Arbitrum), иначе None.
/// Ошибки: NotConfigured — dex.gas_mode; у Arbitrum — dex.arb_sys / dex.arb_owner_public; у Ethereum и Base — режим
/// чаевых («MEV Capture: чаевые сети не заданы» с именем настройки); NotApplicable — модель legacy.
pub fn prepare(ctx: &Ctx, fx: &mut Fixed) -> GatewayResult<Option<(Address, Address)>> {
    if !matches!(fx.hook, HookKind::Mev(_)) {
        return Ok(None);
    }
    match gas_mode::read(ctx)? {
        GasMode::Eip1559L1 => Ok(Some((
            ctx.addr("dex.arb_sys")?,
            ctx.addr("dex.arb_owner_public")?,
        ))),
        GasMode::Ethereum | GasMode::OpStack => {
            let mode = tip_mode::read(ctx).map_err(|mut e| {
                e.message = format!("MEV Capture: чаевые сети не заданы — {}", e.message);
                e
            })?;
            fx.tips = Some(U256::from(max_tip(&mode)));
            Ok(None)
        }
        GasMode::Legacy => Err(ctx.err(
            ErrorCode::NotApplicable,
            "MEV Capture: у модели газа legacy нет приоритетной комиссии — комиссия крючка не считается",
        )),
    }
}
