//! Файл: venues/bsc_dex/exec/executor/sale_probe.rs
//! Что делает: решение 614 — проба ПРОДАЖИ с minOut 1 ед. для пере-замера (решения 247, 526) вместе с замером налога:
//! тот же один запрос eth_simulateV1, что у sim.rs run, а вокруг execute — чтения остатков монеты (exec/exit_tax.rs).
//! Отказ чтения замер не портит: налог «не измерен». Прочие пробы исполнителя идут через sim.rs run, как раньше.
//! Кто вызывает: exec/executor/remeasure.rs.
//! От чего зависит: check/simulate.rs, exec/exit_tax.rs, exec/executor/{call, pool_pass}.rs.
//! Настройки: нет.

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::TradeRequest;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::check::simulate::{self, Base, Call, CallResult};
use super::super::super::ctx::Ctx;
use super::super::exit_tax::Reads;
use super::call::ExecCall;

/// Проба execute и налог той же продажи, %. Принимает: запрос, вызов, кошелёк, (номер, время) блока сборки. Возвращает:
/// итог execute как у sim.rs run; налог (None — не измерен или обмен откатился). Ошибки: узел, BadResponse.
pub async fn run(
    ctx: &Ctx,
    req: &TradeRequest,
    c: &ExecCall,
    wallet: Address,
    (at, now): (u64, u64),
) -> GatewayResult<(CallResult, Option<Decimal>)> {
    let reads = Reads::call(ctx, &req.asset, c, wallet);
    let around = reads.as_ref().map(Reads::calls).unwrap_or_default();
    let n = around.len();
    let mut calls = around.clone();
    calls.push(Call {
        from: wallet,
        to: c.executor,
        input: c.data(),
    });
    calls.extend(around);
    let value = c.value();
    let values = if value.is_zero() {
        vec![]
    } else {
        vec![(n, value)]
    };
    let base = Base::for_ctx(ctx, at, now)?;
    let mut res = simulate::run_valued(ctx, &calls, &values, base).await?;
    if res.len() != calls.len() {
        let why = "eth_simulateV1: число итогов не совпало";
        return Err(ctx.err(ErrorCode::BadResponse, why));
    }
    let tax = reads.and_then(|r| r.tax(&res[..n], &res[n], &res[n + 1..]));
    let r = res.swap_remove(n);
    // Решение 401: как у sim.rs run.
    super::pool_pass::on_sim(ctx.place.id, c, &r);
    Ok((r, tax))
}
