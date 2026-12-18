//! Файл: venues/bsc_dex/node/block_at.rs
//! Что делает: решение 576 (бывш. 517 release-1216) — блок по номеру с узла сети площадки: время (секунды и миллисекунды, как
//! node/head_age.rs::fetch) и хеш блока. Хеш нужен, чтобы сверить, что квитанция и блок — одна версия высоты N
//! (без этого номер N нельзя объявлять головой). Запрос идёт через общую очередь темпа (node/pace.rs).
//! Кто вызывает: wallet/events_lift.rs (подъём головы по проверенной квитанции зачисления).
//! От чего зависит: ctx.rs, node/rpc.rs (call), node/call.rs (block_tag), node/block_ms.rs, node/head_age.rs (BlockTime).
//! Настроек нет (темп — настройки node/pace.rs).
//!
//! Источник: eth_getBlockByNumber — execution-apis, схема блока (поля hash, timestamp, mixHash)
//! https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/schemas/block.yaml ;
//! доля секунды — mixHash (BEP-520, node/block_ms.rs). Узел не знает блок — ответ null.

use alloy_primitives::{B256, U64};
use serde::Deserialize;
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::call::block_tag;
use super::head_age::BlockTime;
use super::rpc;

/// Поля блока из eth_getBlockByNumber: хеш, timestamp и mixHash (нет — доля секунды 0, node/block_ms.rs).
#[derive(Deserialize)]
struct RawBlock {
    hash: B256,
    timestamp: U64,
    #[serde(rename = "mixHash", default)]
    mix_hash: Option<B256>,
}

/// Что делает: блок по номеру через очередь темпа.
/// Принимает: окружение, номер блока. Возвращает: Some((время блока, хеш блока)); None — узел блок не знает.
/// Ошибки: узел (как rpc::call).
pub async fn fetch(ctx: &Ctx, number: u64) -> GatewayResult<Option<(BlockTime, B256)>> {
    let b: Option<RawBlock> = rpc::call(
        ctx,
        "eth_getBlockByNumber",
        json!([block_tag(number), false]),
    )
    .await?;
    Ok(b.map(|b| {
        let secs = b.timestamp.to::<u64>();
        let t = BlockTime {
            secs,
            millis: super::block_ms::millis_for(ctx, secs, b.mix_hash),
        };
        (t, b.hash)
    }))
}
