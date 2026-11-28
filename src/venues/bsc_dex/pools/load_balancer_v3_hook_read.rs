//! Файл: venues/bsc_dex/pools/load_balancer_v3_hook_read.rs
//! Что делает: решение 452 — разбор ответов пачки чтения пула Balancer V3 по порядку (Cursor) и параметров крючка
//! комиссии на блоке: StableSurge (наибольшая комиссия, порог), MEV Capture (включён ли налог, наибольшая комиссия,
//! множитель и порог пула) и чаевые, которые увидит крючок MEV Capture (MevTip): на Arbitrum (dex.gas_mode =
//! eip1559_l1) ArbOS не собирает чаевые — 0, собирает — верхняя оценка наших чаевых по send.tip_mode; на Ethereum и Base OP Stack (type-2: tx.gasprice − block.basefee =
//! оплаченные чаевые) — верхняя оценка наших чаевых по send.tip_mode (как aero_mev::tax), прекомпайлы ArbSys не
//! читаются. Вынесено из load_balancer_v3_kinds.rs (предел размера файла).
//! Кто вызывает: pools/load_balancer_v3_kinds.rs; pools/load_balancer_v3.rs (MevTip).
//! От чего зависит: abi_balancer_v3_kinds.rs, balancer_v3_hooks.rs, core/types (V3Hook).
//! Настройки: нет (MevTip собирает load_balancer_v3.rs по dex.gas_mode, dex.arb_sys, dex.arb_owner_public,
//! send.tip_mode).
//!
//! Источник: balancer-deployments@b55dc2b8 build-info 20250403-v3-stable-surge-hook-v2 StableSurgeHook.sol L94-L101
//! (getMaxSurgeFeePercentage / getSurgeThresholdPercentage), 20250212-v3-mev-capture-hook MevCaptureHook.sol L149-L221
//! (isMevTaxEnabled, getMaxMevSwapFeePercentage, getPoolMevTaxMultiplier, getPoolMevTaxThreshold), L353-L355
//! (чаевые = tx.gasprice − block.basefee; balancer-v3-monorepo pkg/pool-hooks/contracts/MevCaptureHook.sol
//! _getPriorityGasPrice — та же строка, без ветвей под сеть; EIP-1559: tx.gasprice = min(maxFee, basefee + чаевые),
//! значит tx.gasprice − basefee ≤ наших чаевых); OffchainLabs/nitro@ccc5c828 arbos/tx_processor.go L995-L1035 (GASPRICE —
//! базовая цена, пока чаевые не собираются; CollectTips: ArbOS 9 — да, ниже 60 — нет, с 60 — флаг);
//! nitro-precompile-interfaces@72f30751 ArbSys.sol L33-L38 (arbOSVersion = 55 + версия), ArbOwnerPublic.sol L90-L92.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::core::types::pool_vault::V3Hook;

use super::abi_balancer_v3_kinds::{
    IArbOwnerPublic, IArbSys, IMevCaptureHook as M, IStableSurgeHook as S,
};
use super::balancer_v3_hooks::HookKind;

/// Сдвиг arbOSVersion к версии ArbOS (ArbSys.sol L33-L38: «55 + версия»).
const ARBOS_OFFSET: u64 = 55;

/// Чаевые, которые увидит крючок MEV Capture у нашей транзакции (tx.gasprice − block.basefee). Не неизменяемое пула:
/// ставит load_balancer_v3::read у копии Fixed на каждое чтение; в памяти — Unset.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum MevTip {
    /// Не задано (пул без крючка MEV Capture; копия в памяти). У пула с крючком — котировки нет.
    #[default]
    Unset,
    /// Arbitrum (dex.gas_mode = eip1559_l1): в пачке ArbSys.arbOSVersion и ArbOwnerPublic.getCollectTips; `tip` —
    /// верхняя оценка наших чаевых (wei за газ) на случай сбора чаевых ArbOS; None — send.tip_mode не задана.
    Arb {
        sys: Address,
        owner: Address,
        tip: Option<U256>,
    },
    /// Ethereum / Base OP Stack: type-2 оплачивает чаевые всегда — верхняя оценка наших чаевых, wei за газ.
    Paid(U256),
}

/// Ответы пачки по порядку calls.
pub struct Cursor<'a> {
    pub got: &'a [Result<Bytes, String>],
    pub at: usize,
}

impl<'a> Cursor<'a> {
    /// Следующий ответ. Ошибки (текст): откат вызова, нет ответа.
    pub fn take(&mut self) -> Result<&'a Bytes, String> {
        let i = self.at;
        self.at += 1;
        match self.got.get(i) {
            Some(Ok(b)) => Ok(b),
            Some(Err(w)) => Err(format!("вызов вида {i} откатился: {w}")),
            None => Err(format!("нет ответа на вызов вида {i}")),
        }
    }
}

/// Параметры крючка комиссии на блоке. Принимает: крючок, чаевые (MevTip), ответы. Ошибки (текст): не по ABI, версия
/// ArbOS не прочитана, чаевые не заданы (Unset; ArbOS собирает чаевые, а send.tip_mode не задана).
pub fn hook(k: HookKind, tip: MevTip, cur: &mut Cursor) -> Result<V3Hook, String> {
    let dec = |e: alloy::sol_types::Error| format!("крючок не по ABI: {e}");
    Ok(match k {
        HookKind::None => V3Hook::None,
        HookKind::Surge(_) => V3Hook::Surge {
            max: S::getMaxSurgeFeePercentageCall::abi_decode_returns(cur.take()?).map_err(dec)?,
            threshold: S::getSurgeThresholdPercentageCall::abi_decode_returns(cur.take()?)
                .map_err(dec)?,
        },
        HookKind::Mev(_) => {
            let enabled = M::isMevTaxEnabledCall::abi_decode_returns(cur.take()?).map_err(dec)?;
            let max = M::getMaxMevSwapFeePercentageCall::abi_decode_returns;
            let max = max(cur.take()?).map_err(dec)?;
            let mult = M::getPoolMevTaxMultiplierCall::abi_decode_returns;
            let mult = mult(cur.take()?).map_err(dec)?;
            let thr =
                M::getPoolMevTaxThresholdCall::abi_decode_returns(cur.take()?).map_err(dec)?;
            let mev = |priority: U256| V3Hook::Mev {
                enabled,
                max,
                multiplier: mult,
                threshold: thr,
                priority,
            };
            let tip = match tip {
                MevTip::Unset => {
                    return Err("чаевые для крючка MEV Capture не заданы — котировки нет".into());
                }
                MevTip::Paid(t) => return Ok(mev(t)),
                MevTip::Arb { tip, .. } => tip,
            };
            let ver = IArbSys::arbOSVersionCall::abi_decode_returns(cur.take()?).map_err(dec)?;
            let tips = cur.take();
            let ver = ver.saturating_sub(U256::from(ARBOS_OFFSET));
            // tx_processor.go L995-L1015: ArbOS 9 — чаевые собираются, ниже 60 — нет, с 60 — флаг getCollectTips.
            let collect = if ver == U256::from(9u8) {
                true
            } else if ver < U256::from(60u8) {
                false
            } else {
                IArbOwnerPublic::getCollectTipsCall::abi_decode_returns(tips?).map_err(dec)?
            };
            if !collect {
                return Ok(mev(U256::ZERO));
            }
            // ArbOS собирает чаевые: GASPRICE = цена газа транзакции, крючок видит наши чаевые — верхняя оценка по
            // send.tip_mode (как aero_mev::tax; комиссия не ниже настоящей).
            match tip {
                Some(t) => mev(t),
                None => {
                    return Err(format!(
                        "ArbOS {ver} собирает чаевые: комиссия крючка MEV Capture зависит от наших чаевых, а \
                         send.tip_mode не задана — котировки нет"
                    ));
                }
            }
        }
    })
}
