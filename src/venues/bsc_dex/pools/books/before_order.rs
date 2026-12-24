//! Файл: venues/bsc_dex/pools/books/before_order.rs
//! Что делает: решение 585 ч. 4 (суд 23.12.2026) — чтение пулов перед ордером: книга Clober V1 читается ровно одним шагом.
//! Лучшая цена вышла из окна прошлого чтения — отказ LEFT до отправки, второго шага нет; пул уходит на внеочередное
//! фоновое чтение (books/load.rs loaded → settle_reread.rs reread: до него недостоверен, читает новая голова), сделка по
//! нему — со следующего. Метка — на задаче tokio; фоновое чтение и сверка идут без неё (до двух шагов).
//! Решение 612: так же постоянное рынка (market_rule.rs) Nabla, BrownFi и книг: его ещё нет (своя настройка сменилась, на цепи
//! сменилось) — перед ордером его не читают, отказ NOT_READ (constant) и фоновое чтение (queue).
//! Кто вызывает: quote/verify.rs, quote/cycle_legs.rs, exec/quoter_refetch.rs (scope), books/{load, clober_walk}.rs,
//! pools/{oracle_fresh, nabla_load, brownfi_ladder}.rs. От чего зависит: pools/fusion_book.rs (isolated — решение 463),
//! settle_reread.rs, tokio (task_local). Настроек нет.
use std::future::Future;

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::ctx::Ctx;
use super::super::registry::Registry;

/// Причина отказа: лучшая цена стороны не в прочитанном окне.
pub const LEFT: &str = "цена вышла из прочитанного окна";
/// Причина отказа: постоянное рынка фоном ещё не прочитано.
pub const NOT_READ: &str = "постоянное рынка ещё не прочитано";

tokio::task_local! {
    static ACTIVE: ();
}

/// Чтение `f` пулов сделки перед ордером: книги — одним шагом, оракул THENA Fusion — не в книгу (isolated). Ошибок нет.
pub async fn scope<F: Future>(f: F) -> F::Output {
    ACTIVE.scope((), super::super::fusion_book::isolated(f)).await
}

/// Идёт ли чтение перед ордером. Ошибок нет.
pub(super) fn active() -> bool {
    ACTIVE.try_with(|()| ()).is_ok()
}

/// Можно ли сейчас читать постоянное рынка. Принимает: окружение, id DEX. Ошибки: NoRoute NOT_READ — идёт чтение перед
/// ордером, узел не спрашивается.
pub(in crate::venues::bsc_dex::pools) fn constant(ctx: &Ctx, id: &str) -> GatewayResult<()> {
    if active() {
        return Err(ctx.err(ErrorCode::NoRoute, format!("{id}: {NOT_READ}")));
    }
    Ok(())
}

/// Отказ `got` чтения перед ордером по LEFT или NOT_READ — пул `r` на внеочередное фоновое чтение. Ошибок нет.
pub(in crate::venues::bsc_dex::pools) fn queue<T>(reg: &Registry, r: &PoolRef, block: u64, got: &GatewayResult<T>) {
    let ours = |m: &str| m.contains(LEFT) || m.contains(NOT_READ);
    if active() && got.as_ref().is_err_and(|e| ours(&e.message)) {
        reg.holds().reread(reg, r, block);
    }
}
