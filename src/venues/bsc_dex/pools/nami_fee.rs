//! Файл: venues/bsc_dex/pools/nami_fee.rs
//! Что делает: комиссия обычного отправителя Nami по исходнику FeeOverrideModuleUpgradeable._swapFee — и проверка, что
//! на ближайших секундах она не меняется. Порт 1:1 (целочисленная арифметика Solidity, деление вниз):
//! base = baseFee (feeConfig с alpha1 = alpha2 = 0 — плоская кривая, FeeCurveModuleUpgradeable._feeForTick);
//! источник включён → комиссия сегмента источника на block.timestamp (с плавным переходом blendBps к следующему);
//! cap = 0 → base; иначе side = base + премия стороны, действующая подмена комиссии стороны (feeOverride) с истечением
//! expiresAt и затуханием decayWindow, затем пределы floor / cap.
//! Источник сегментов (INamiFeeSource.segmentAt(timestamp)) зависит только от времени: время обмена — время блока,
//! в который он попадёт, а не блока чтения. Поэтому комиссия, зависящая от времени, принимается только если на
//! каждой целой секунде [T, T + dex.fee_source_horizon_s] она одна и та же и совпадает с swapFee() плагина на T.
//! Источник: Sourcify full match NamiPluginV1Diamond 0x1dec404fd7431b2a05b9c57600e44f2969a8cf2e (Base) —
//! contracts/plugins/modules/FeeOverrideModuleUpgradeable.sol (_swapFee, _segmentFee, _feeOf),
//! contracts/libraries/FeeOverrideStorage.sol; NamiPluginV1Extension 0x3c39da2fa3c0319e7bef3b556a2e2bf3bd1c33b1 —
//! FeeOverrideExtensionModule.sol (feeBounds, feeOverride, feeSource, segmentFees, swapFee = _swapFee текущего тика);
//! NyseFeeSource 0x146669e5670c08730599ed8182ac979c5d04e5d2 (segmentAt — чистая функция времени).
//! Кто вызывает: pools/nami.rs (check), tests/base_algebra_forms_2026_11_28.rs (swap_fee).
//! От чего зависит: ctx.rs, node/rpc.rs, nami_batch.rs.
//! Настройки: dex.fee_source_runtime_hashes, dex.fee_source_horizon_s [DEX].

use super::super::{ctx::Ctx, node::rpc};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy::sol;
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use serde_json::{Value, json};

sol! {
    interface INamiFee {
        function feeOverride() external view returns(uint16 fee0For1,uint16 fee1For0,uint40 expiresAt);
        function segmentFees() external view returns(uint16[16] fees);
        function segmentAt(uint256 timestamp) external view returns(uint8 id,uint8 nextId,uint16 blendBps);
    }
}

/// FeeOverrideModuleUpgradeable.FEE_SOURCE_MAX_SEGMENTS = 16 (константа исходника).
const SEGMENTS: u8 = 16;

/// Параметры комиссии плагина Nami на блоке (геттеры расширения). `base_fee` — feeConfig().baseFee при плоской кривой.
#[derive(Clone, Debug)]
pub struct Params {
    pub base_fee: u16,
    pub source_enabled: bool,
    pub floor: u16,
    pub cap: u16,
    /// premium0For1, premium1For0.
    pub premium: [u16; 2],
    pub decay_window: u32,
    /// fee0For1, fee1For0 (feeOverride()).
    pub fee_override: [u16; 2],
    pub expires_at: u64,
    pub max_discount_bps: u16,
    pub segment_fees: [u16; 16],
}

impl Params {
    /// Что делает: зависит ли комиссия от времени блока. Принимает: —. Возвращает: true — источник включён или cap ≠ 0
    /// (подмена с истечением). Ошибок нет.
    pub fn timed(&self) -> bool {
        self.source_enabled || self.cap != 0
    }
}

/// Что делает: _feeOf — комиссия сегмента, 0 или id вне 16 — базовая. Принимает: параметры, id, базу. Возвращает: число.
fn fee_of(p: &Params, id: u8, base: u128) -> u128 {
    if id >= SEGMENTS {
        return base;
    }
    match p.segment_fees[usize::from(id)] {
        0 => base,
        f => u128::from(f),
    }
}

/// Что делает: комиссия обмена обычного отправителя (порт _swapFee). Принимает: параметры, сегмент источника на `now`
/// (id, nextId, blendBps; None — источник выключен), время блока, сторону. Возвращает: комиссию в миллионных; None —
/// источник включён, а сегмент не передан. Ошибок нет.
pub fn swap_fee(
    p: &Params,
    segment: Option<(u8, u8, u16)>,
    now: u64,
    zero_to_one: bool,
) -> Option<u16> {
    let mut base = u128::from(p.base_fee);
    if p.source_enabled {
        let (id, next_id, blend) = segment?;
        let fee = fee_of(p, id, base);
        base = if blend == 0 || next_id == id {
            fee
        } else {
            let next = fee_of(p, next_id, base);
            let blend = u128::from(blend);
            if fee > next {
                fee - (fee - next) * blend / 10_000
            } else {
                fee + (next - fee) * blend / 10_000
            }
        };
    }
    let cap = u128::from(p.cap);
    if cap == 0 {
        return Some(base as u16);
    }
    let side = base + u128::from(p.premium[usize::from(!zero_to_one)]);
    let mut fee = side;
    let mut over = u128::from(p.fee_override[usize::from(!zero_to_one)]);
    if over != 0 {
        let lowest = side - side * u128::from(p.max_discount_bps) / 10_000;
        over = over.max(lowest);
        if over != side {
            let (now, expires, window) = (
                u128::from(now),
                u128::from(p.expires_at),
                u128::from(p.decay_window),
            );
            if now < expires {
                fee = over;
            } else if now < expires + window {
                let remaining = expires + window - now;
                fee = if over > side {
                    side + (over - side) * remaining / window
                } else {
                    side - (side - over) * remaining / window
                };
            }
        }
    }
    if fee < u128::from(p.floor) {
        fee = u128::from(p.floor);
    } else if fee > cap {
        fee = cap;
    }
    Some(fee as u16)
}

/// Что делает: подтверждает комиссию на блоке и её неизменность на горизонте.
/// Принимает: окружение, id DEX, плагин, канонический селектор блока, параметры, адрес источника, swapFee обеих сторон.
/// Возвращает: комиссию обмена (обе стороны равны). Ошибки: NotApplicable (стороны разные, порт расходится со swapFee,
/// комиссия меняется на горизонте, код источника не из dex.fee_source_runtime_hashes), NotConfigured (горизонт или
/// хеши источника не заданы при комиссии, зависящей от времени), узел.
pub(super) async fn confirm(
    ctx: &Ctx,
    id: &str,
    tag: &Value,
    p: &Params,
    source: Address,
    sides: (u16, u16),
) -> GatewayResult<u16> {
    let bad = |m: &str| ctx.err(ErrorCode::NotApplicable, format!("Nami: {m}"));
    if sides.0 != sides.1 || sides.0 == 0 {
        return Err(bad(
            "комиссии сторон разные или нулевые — направленная комиссия не поддержана",
        ));
    }
    if !p.timed() {
        return (swap_fee(p, None, 0, true) == Some(sides.0))
            .then_some(sides.0)
            .ok_or_else(|| bad("baseFee расходится со swapFee"));
    }
    let horizon = ctx.dex_int("dex.fee_source_horizon_s", id)?;
    let start = timestamp(ctx, tag).await?;
    let segments = if p.source_enabled {
        let hashes: Vec<B256> = ctx
            .dex_list("dex.fee_source_runtime_hashes", id)?
            .iter()
            .filter_map(|h| h.trim().parse().ok())
            .collect();
        let code: Bytes = rpc::call(ctx, "eth_getCode", json!([source, tag])).await?;
        if code.is_empty() || !hashes.contains(&keccak256(&code)) {
            return Err(bad(
                "код источника комиссии не из dex.fee_source_runtime_hashes",
            ));
        }
        let calls: Vec<_> = (start..=start.saturating_add(horizon))
            .map(|t| {
                super::nami_batch::view(
                    tag,
                    source,
                    INamiFee::segmentAtCall {
                        timestamp: U256::from(t),
                    },
                )
            })
            .collect();
        let mut out = Vec::with_capacity(calls.len());
        for raw in rpc::batch(ctx, &calls).await? {
            let raw: Bytes = serde_json::from_str(raw?.get())
                .map_err(|e| ctx.err(ErrorCode::BadResponse, format!("segmentAt: {e}")))?;
            let s = super::nami_batch::decode(
                &raw,
                INamiFee::segmentAtCall {
                    timestamp: U256::ZERO,
                },
            )?;
            out.push(Some((s.id, s.nextId, s.blendBps)));
        }
        out
    } else {
        vec![
            None;
            usize::try_from(horizon)
                .unwrap_or(usize::MAX)
                .saturating_add(1)
                .min(1 << 16)
        ]
    };
    for (i, segment) in segments.iter().enumerate() {
        let now = start + i as u64;
        for side in [true, false] {
            if swap_fee(p, *segment, now, side) != Some(sides.0) {
                return Err(bad(
                    "комиссия источника или подмены меняется на горизонте dex.fee_source_horizon_s",
                ));
            }
        }
    }
    Ok(sides.0)
}

/// Что делает: время канонического блока. Принимает: окружение, селектор {"blockHash", "requireCanonical"}.
/// Возвращает: timestamp заголовка. Ошибки: узел, ответ не по формату.
pub(super) async fn timestamp(ctx: &Ctx, tag: &Value) -> GatewayResult<u64> {
    #[derive(serde::Deserialize)]
    struct Header {
        timestamp: alloy_primitives::U64,
    }
    let head: Header =
        rpc::call(ctx, "eth_getBlockByHash", json!([tag["blockHash"], false])).await?;
    Ok(head.timestamp.to::<u64>())
}

/// Что делает: вызовы геттеров подмены и сегментных комиссий для пачки. Принимает: селектор блока, плагин.
/// Возвращает: два запроса пачки (feeOverride, segmentFees). Ошибок нет.
pub(super) fn views(tag: &Value, plugin: Address) -> [super::nami_batch::Request; 2] {
    [
        super::nami_batch::view(tag, plugin, INamiFee::feeOverrideCall {}),
        super::nami_batch::view(tag, plugin, INamiFee::segmentFeesCall {}),
    ]
}

/// Что делает: разбирает ответы `views`. Принимает: ответы пачки. Возвращает: (fee0For1, fee1For0, expiresAt) и 16
/// комиссий сегментов. Ошибки: ответ не по ABI.
pub(super) fn parse(raw: &[Bytes; 2]) -> GatewayResult<([u16; 2], u64, [u16; 16])> {
    let o = super::nami_batch::decode(&raw[0], INamiFee::feeOverrideCall {})?;
    let s = super::nami_batch::decode(&raw[1], INamiFee::segmentFeesCall {})?;
    Ok(([o.fee0For1, o.fee1For0], o.expiresAt.to::<u64>(), s))
}
