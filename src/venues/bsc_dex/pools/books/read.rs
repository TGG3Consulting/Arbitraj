//! Файл: venues/bsc_dex/pools/books/read.rs
//! Что делает: решение 585 ч. 4 (группа 1) — общее для книг ончейн Clober V1 / Lighter V1 / Mangrove: пачка eth_call
//! переменной длины одним шагом (куски dex.load_batch — одновременно), проверка кода роли по keccak из настроек, отказ.
//! Кто вызывает: pools/books/{clober_v1, clober_walk, lighter_v1, mangrove, load}.rs.
//! От чего зависит: node/rpc.rs, nami_batch.rs, solidly_classic_factory.rs (plain — keccak кода).
//! Настройки: dex.load_batch [DEX] (размер пачки).
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes};
use serde_json::Value;

use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::super::ctx::Ctx;
use super::super::super::node::rpc;
use super::super::families::Family;
use super::super::nami_batch::{self as batch, Request};

/// Отказ книги вида `name`: рынок, роли или ответы не подтверждены на блоке.
pub(super) fn bad(ctx: &Ctx, name: &str) -> GatewayError {
    ctx.err(ErrorCode::NotApplicable, format!("{name}: рынок, роли или ответы книги не подтверждены на блоке"))
}

/// Один логический шаг чтения: `calls` кусками dex.load_batch, куски — одновременно. Возвращает: итог каждого вызова по
/// порядку (откат одного вызова — его Err, остальные целы). Ошибки всего шага: NotConfigured, связь с узлом.
pub(super) async fn many(ctx: &Ctx, f: &Family, calls: Vec<Request>) -> GatewayResult<Vec<GatewayResult<Bytes>>> {
    let size = ctx.dex_int("dex.load_batch", f.id)?.max(1) as usize;
    let parts = futures_util::future::try_join_all(calls.chunks(size).map(|part| rpc::batch(ctx, part))).await?;
    let bytes = |raw: Box<serde_json::value::RawValue>| {
        serde_json::from_str::<Bytes>(raw.get()).map_err(|e| ctx.err(ErrorCode::BadResponse, format!("Ответ пачки не байты: {e}")))
    };
    Ok(parts.into_iter().flatten().map(|item| item.and_then(bytes)).collect())
}

/// Один вызов на блоке. Ошибки: узел, ответ не по ABI.
pub(super) async fn one<C: SolCall + Clone>(ctx: &Ctx, at: &Value, to: Address, c: C) -> GatewayResult<C::Return> {
    let [raw] = batch::read(ctx, [batch::view(at, to, c.clone())]).await?;
    batch::decode(&raw, c)
}

/// Код роли `name` (адрес — настройка `addr_key`, keccak — `hash_key`) на блоке. Возвращает: адрес. Ошибки:
/// NotConfigured, NotApplicable (код другой), узел.
pub(super) async fn role(ctx: &Ctx, f: &Family, addr_key: &str, hash_key: &str, at: &Value) -> GatewayResult<Address> {
    let addr = ctx.dex_addr(addr_key, f.id)?;
    let hash = ctx.dex_text(hash_key, f.id)?.parse::<B256>().map_err(|_| ctx.err(ErrorCode::NotConfigured, format!("{hash_key}: не keccak")))?;
    super::super::solidly_classic_factory::plain(ctx, addr, hash, at).await?;
    Ok(addr)
}
