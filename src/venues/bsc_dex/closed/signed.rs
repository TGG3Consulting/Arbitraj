//! Файл: venues/bsc_dex/closed/signed.rs
//! Что делает: решение 670 — обмен по подписанной котировке в Ethereum (Hashflow, 0x, AirSwap, Native, Tokenlon, Swaap, Renegade, Textile,
//! Dexalot, Gladius, Raindex, Epsilon): его транзакцию отправляем мы, поэтому она тоже уходит только строителям. Все эти источники
//! зовут exec/txs.rs send внутри hashflow/dispatch.rs submit — оттуда обмен и приходит сюда, сами источники не меняются.
//! Готового строителя нет — отказ до подписи (closed/path.rs stopped). Билет продажи сделки не вошёл — продажа возвращается ядру за новой
//! котировкой сразу (gateway/closed_sale.rs Missed): второй раз тот же билет не отправить.
//! Кто вызывает: exec/txs.rs send_with_gas. От чего зависит: closed/{path, send, stop}.rs, hashflow/dispatch.rs (current),
//! exec/restart_row.rs. Настройки: нет своих.

use alloy_primitives::{Bytes, TxKind, U256};

use crate::core::types::{Side, TxOutcome};
use crate::gateway::closed_sale::{self, Why};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::exec::restart_row;
use super::super::exec::txs::{Done, Env};
use super::super::hashflow;
use super::super::tokenlon::private_node::Measurement;
use super::super::wallet::{inflows::SwapGuard, nonce::Slot};
use super::path::{self, Purpose};
use super::send::{self, Fees};
use super::stop;

/// Обмен, который пришёл в открытый канал Ethereum. Принимает: как exec/txs.rs send и замер газа Tokenlon. Ошибки: нет строителя; не
/// подписанная котировка — отказ (в открытый канал обмен не уходит никогда); как closed/send.rs.
pub(in crate::venues::bsc_dex) async fn send(
    env: &Env,
    slot: &Slot,
    (to, data, value): (TxKind, Bytes, U256),
    (keep, cap): (Option<SwapGuard>, Option<U256>),
    measured: Option<&Measurement>,
) -> GatewayResult<Done> {
    let ctx = &env.ctx;
    let (Some((req, parse)), TxKind::Call(to)) = (hashflow::current(), to) else {
        let why = "обмен в открытый канал Ethereum не уходит (решение 670) — не подписано и не отправлено";
        return Err(ctx.err(ErrorCode::NotApplicable, why));
    };
    if req.side == Side::Buy {
        stop::paused(ctx, &req.asset)?;
    }
    let Some(way) = path::choose(ctx, Purpose::of(req.side)) else {
        return Err(path::stopped(ctx, &req));
    };
    let fees = Fees { measured, ..Fees::default() };
    let out = Box::pin(send::send(env, slot, &way, (to, data, value), (keep, cap), fees, &req));
    let done = restart_row::scope(req.clone(), parse, out).await?;
    if req.side == Side::Sell && req.exit_position && done.chain.outcome == TxOutcome::NotIncluded && done.cancel.is_none() {
        closed_sale::hand(&req.deal_id, Why::Missed);
        let why = format!("закрытая продажа по подписанной котировке не вошла (tx {}), газ не потрачен — нужна новая котировка", done.chain.hash);
        return Err(ctx.err(ErrorCode::QueueHalted, why));
    }
    Ok(done)
}
