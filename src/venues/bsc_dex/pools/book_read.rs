//! Файл: venues/bsc_dex/pools/book_read.rs
//! Что делает: решение 585 ч. 4 (группа 1) — общее для книг ончейн Clober V1 / Lighter V1 / Mangrove: пачка eth_call
//! переменной длины одним блоком (dex.load_batch за запрос), проверка кода роли по keccak из настроек, проверка
//! кандидата (verify) и разбор отказа, разбор адреса-кандидата.
//! Кто вызывает: pools/{clober_v1, lighter_v1, mangrove}.rs.
//! От чего зависит: node/rpc.rs, nami_batch.rs, solidly_classic_factory.rs (plain — keccak кода), verify_woo.rs (found).
//! Настройки: dex.load_batch [DEX] (размер пачки).
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes};
use serde_json::Value;

use crate::core::types::{PoolRef, book_levels::LevelBook};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::families::Family;
use super::nami_batch::{self as batch, Request};
use super::verify::{Candidate, Verdict};

/// Отказ книги вида `name`: рынок, роли или ответы не подтверждены на блоке.
pub(super) fn bad(ctx: &Ctx, name: &str) -> GatewayError {
    ctx.err(ErrorCode::NotApplicable, format!("{name}: рынок, роли или ответы книги не подтверждены на блоке"))
}

/// Пачка `calls` одним блоком кусками dex.load_batch. Возвращает: ответы по порядку. Ошибки: NotConfigured, узел,
/// BadResponse (ответ не байты).
pub(super) async fn many(ctx: &Ctx, f: &Family, calls: Vec<Request>) -> GatewayResult<Vec<Bytes>> {
    let size = ctx.dex_int("dex.load_batch", f.id)?.max(1) as usize;
    let mut out = Vec::with_capacity(calls.len());
    for part in calls.chunks(size) {
        for item in rpc::batch(ctx, part).await? {
            let raw = item?;
            out.push(serde_json::from_str::<Bytes>(raw.get()).map_err(|e| ctx.err(ErrorCode::BadResponse, format!("Ответ пачки не байты: {e}")))?);
        }
    }
    Ok(out)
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
    super::solidly_classic_factory::plain(ctx, addr, hash, at).await?;
    Ok(addr)
}

/// Будущее чтения книги кандидата на последнем блоке.
pub(super) type Load<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = GatewayResult<LevelBook>> + Send + 'a>>;

/// Проверка кандидата книги: рынок — адрес кандидата, книга читается и не пуста. Принимает: окружение, кандидата,
/// имя вида, чтение (рынок, пара, блок). Возвращает: итог (Taken — PoolRef::Multi{рынок, пара}). Ошибок нет.
pub(super) async fn verify<'a, F>(ctx: &'a Ctx, c: &'a Candidate, name: &str, load: F) -> Verdict
where
    F: FnOnce(Address, (Address, Address), Value) -> Load<'a>,
{
    let Ok(market) = c.pool.parse::<Address>() else {
        return Verdict::Rejected(format!("{name}: нужен адрес рынка"));
    };
    let (token0, token1) = super::discover::sorted(c.coin, c.quote);
    let check = async {
        let at = super::nami::block(ctx, "latest").await?;
        let book = load(market, (token0, token1), at).await?;
        if book.empty() {
            return Err(ctx.err(ErrorCode::NotApplicable, format!("{name}: у пары нет открытых заявок")));
        }
        Ok(PoolRef::Multi { contract: market, token0, token1 })
    }
    .await;
    match check {
        Ok(p) => Verdict::Taken(Box::new(super::verify_woo::found(c, p))),
        Err(e) if e.code == ErrorCode::NotApplicable => Verdict::Rejected(e.message),
        Err(e) => Verdict::Failed(e.message),
    }
}
