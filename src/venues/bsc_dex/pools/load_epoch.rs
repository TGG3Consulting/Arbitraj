//! Файл: venues/bsc_dex/pools/load_epoch.rs
//! Что делает: решение 622 (К23) — чтение пула, начатое до того, как адрес ключа разошёлся с записью кошелька, свой итог
//! не отдаёт: оно могло идти под чужим адресом. Ответ — StaleData, пул читается заново (как сдвиг настроек,
//! settings_epoch.rs). Запросов не добавляет: сравнение двух чисел в памяти.
//! Кто вызывает: pools/load.rs (entry, refresh), pools/{load_batch, load_batch_par}.rs, check/hook_batch.rs.
//! От чего зависит: pools/load.rs (state), pools/load_batch.rs (states), settings/accounts/edit_address.rs (эпоха адреса).
//! Настройки: нет.

use alloy_primitives::Address;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::families::Family;
use super::load::{self, Loaded};
use super::load_batch::{self, Miss, Want};
use super::registry::Registry;

/// Эпоха адреса кошелька до чтения. Ошибок нет.
pub fn now(ctx: &Ctx) -> u64 {
    ctx.settings.accounts().address_epoch()
}

/// Адрес сменился с эпохи `seen` — ошибка «прочитать заново»; None — не сменился. Ошибок нет.
pub fn moved(ctx: &Ctx, seen: u64) -> Option<GatewayError> {
    (now(ctx) != seen).then(|| ctx.err(ErrorCode::StaleData, "адрес кошелька сменился во время чтения — повтор"))
}

/// Чтение состояния пула на блоке (load.rs state) с проверкой эпохи адреса. Принимает и возвращает: как load::state.
/// Ошибки: как у load::state; StaleData — адрес сменился.
#[allow(clippy::too_many_arguments)]
pub fn state<'a>(
    ctx: &'a Ctx,
    tokens: &'a Tokens,
    reg: &'a Registry,
    f: &'a Family,
    reference: &'a PoolRef,
    spacing: Option<i32>,
    step: Option<u32>,
    usdt: Address,
    pair: (Address, Address),
    block: u64,
) -> BoxFuture<'a, GatewayResult<Loaded>> {
    let seen = now(ctx);
    let read = load::state(ctx, tokens, reg, f, reference, spacing, step, usdt, pair, block);
    Box::pin(async move {
        let out = read.await?;
        match moved(ctx, seen) {
            Some(e) => Err(e),
            None => Ok(out),
        }
    })
}

/// Чтение пачки пулов на блоке (load_batch.rs states) с проверкой эпохи адреса: сменился — вся пачка заново. Своего
/// ожидания нет: итог прежнего будущего. Принимает и возвращает: как load_batch::states. Ошибок нет: причина — у пула.
pub fn states<'a>(
    ctx: &'a Ctx,
    tokens: &'a Tokens,
    reg: &'a Registry,
    wants: &'a [Want<'a>],
    block: u64,
) -> impl Future<Output = Vec<Result<Loaded, Miss>>> + 'a {
    let seen = now(ctx);
    load_batch::states(ctx, tokens, reg, wants, block).map(move |out| match moved(ctx, seen) {
        Some(e) => wants.iter().map(|_| Err(e.clone())).collect(),
        None => out,
    })
}
