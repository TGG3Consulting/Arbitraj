//! Файл: venues/bsc_dex/pools/load_epoch.rs
//! Что делает: решение 622 (К23) — чтение пула, начатое до того, как адрес ключа разошёлся с записью кошелька, свой итог
//! не отдаёт: оно могло идти под чужим адресом. Ответ — StaleData, пул читается заново (как сдвиг настроек,
//! settings_epoch.rs). Запросов не добавляет: сравнение двух чисел в памяти.
//! Кто вызывает: pools/load.rs (реэкспорт state), pools/load_batch.rs (states).
//! От чего зависит: pools/load.rs (state_of), settings/accounts/edit_address.rs (эпоха адреса).
//! Настройки: нет.

use alloy_primitives::Address;
use futures_util::future::BoxFuture;

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::families::Family;
use super::load::{Loaded, state_of};
use super::registry::Registry;

/// Эпоха адреса кошелька до чтения. Ошибок нет.
pub fn now(ctx: &Ctx) -> u64 {
    ctx.settings.accounts().address_epoch()
}

/// Адрес сменился с эпохи `seen` — ошибка «прочитать заново»; None — не сменился. Ошибок нет.
pub fn moved(ctx: &Ctx, seen: u64) -> Option<GatewayError> {
    (now(ctx) != seen).then(|| ctx.err(ErrorCode::StaleData, "адрес кошелька сменился во время чтения — повтор"))
}

/// Чтение состояния пула на блоке (load.rs state_of) с проверкой эпохи адреса. Принимает и возвращает: как state_of.
/// Ошибки: как у state_of; StaleData — адрес сменился.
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
    let read = state_of(ctx, tokens, reg, f, reference, spacing, step, usdt, pair, block);
    Box::pin(async move {
        let out = read.await?;
        match moved(ctx, seen) {
            Some(e) => Err(e),
            None => Ok(out),
        }
    })
}
