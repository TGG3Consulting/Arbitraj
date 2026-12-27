//! Файл: venues/bsc_dex/closed/signed.rs
//! Что делает: решение 670 — обмен по подписанной котировке в Ethereum (Hashflow, 0x, AirSwap, Native, Tokenlon, Swaap, Renegade, Textile,
//! Dexalot, Gladius, Raindex, Epsilon): его транзакцию отправляем мы, поэтому она тоже уходит только строителям. Все эти источники
//! зовут exec/txs.rs send внутри hashflow/dispatch.rs submit — оттуда обмен и приходит сюда, сами источники не меняются.
//! Готового строителя нет — отказ до подписи (closed/path.rs stopped). Билет продажи сделки не вошёл — продажа возвращается ядру за новой
//! котировкой на следующий блок (closed/sale.rs back): второй раз тот же билет не отправить. Так же — если монету забирает человек.
//! Кто вызывает: exec/txs.rs send_with_gas. От чего зависит: closed/{path, send, stop}.rs, hashflow/dispatch.rs (current),
//! exec/restart_row.rs. Настройки: нет своих.

use alloy_primitives::{Bytes, TxKind, U256};

use crate::core::types::{Side, TxOutcome};
use crate::gateway::closed_sale;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::exec::restart_row;
use super::super::exec::txs::{Done, Env};
use super::super::hashflow;
use super::super::tokenlon::private_node::Measurement;
use super::super::wallet::{inflows::SwapGuard, nonce::Slot};
use super::path::{self, Purpose};
use super::send::{self, Fees};
use super::{sale, stop};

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
    let exit = sale::exit(&req);
    let _busy = exit.then(|| closed_sale::start(&req.deal_id));
    if exit && closed_sale::asked(&req.deal_id) {
        return Err(sale::back(ctx, &req, "её забирает человек"));
    }
    let Some(way) = path::choose(ctx, Purpose::of(req.side)) else {
        return Err(path::stopped(ctx, &req));
    };
    let from = sale::head(env);
    let fees = Fees { measured, ..Fees::default() };
    let out = Box::pin(send::send(env, slot, &way, (to, data, value), (keep, cap), fees, Some(&req)));
    let done = restart_row::scope(req.clone(), parse, out).await?;
    if exit && done.chain.outcome == TxOutcome::NotIncluded && done.cancel.is_none() {
        sale::noted(env, &req, from).await;
        let why = format!("подписанная котировка не вошла (tx {}), газ не потрачен — нужна новая", done.chain.hash);
        return Err(sale::back(ctx, &req, &why));
    }
    // Nonce заняла другая наша транзакция, а человек просит монету — отдать с фактом попытки: запись шага ещё открыта, и без факта
    // hashflow/dispatch.rs submit назвал бы исход неизвестным, а просьба пропала бы.
    if exit && done.chain.outcome == TxOutcome::NotIncluded && closed_sale::asked(&req.deal_id) {
        let e = ctx.err(ErrorCode::TxNotIncluded, "Nonce заняла другая транзакция кошелька").with_tx(done.chain);
        return Err(sale::given(ctx, &req, e));
    }
    // Обмен откатился — то же, а газ отката — в затраты сделки. Без просьбы откат разбирает источник котировки, как раньше.
    if exit && done.chain.outcome == TxOutcome::Reverted && closed_sale::asked(&req.deal_id) {
        let e = ctx.err(ErrorCode::SwapReverted, "Обмен откатился в блоке (газ сгорел)").with_tx(done.chain).swap_reverted();
        return Err(sale::given(ctx, &req, e));
    }
    if exit && done.chain.outcome == TxOutcome::Included {
        closed_sale::done(&req.deal_id);
    }
    Ok(done)
}

#[cfg(test)]
#[path = "signed_tests.rs"]
mod tests;
