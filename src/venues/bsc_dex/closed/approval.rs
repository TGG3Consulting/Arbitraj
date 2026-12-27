//! Файл: venues/bsc_dex/closed/approval.rs
//! Что делает: решение 730 — разрешение (approve) перед обменом в Ethereum уходит строителям, как сам обмен: открытым каналом его видно до
//! блока, и чужой бот узнаёт, какой кошелёк какую монету сейчас продаст или купит.
//! - Строители, чаевые и число целевых блоков — как у закрытой продажи: своей прибыли у разрешения нет, а место в блоке нужно.
//! - Не вошло — газа нет, nonce свободен: новая попытка на следующий блок, до send.sell_misses_max попыток (не задана — 3). Продажу сделки
//!   повторяет closed/sale.rs repeat со свежей ценой и отдаёт место в очереди кошелька, поэтому её разрешение здесь — одна попытка.
//! - Готового строителя нет — отказ до подписи: в открытый канал разрешение не уходит. Отзыв (цель Revoke) обмена не предваряет и идёт
//!   открытым, как раньше.
//!
//! Кто вызывает: exec/txs.rs send_with_gas (цель Approve в Ethereum: exec/swap_send.rs send_approvals — покупка, продажа, круг, разрешения
//! заранее). От чего зависит: closed/{path, sale, send}.rs. Настройки: send.sell_misses_max; через sale.rs — send.sell_tip_gwei,
//! send.sell_target_blocks.

use alloy_primitives::{Bytes, TxKind, U256};

use crate::core::types::TxOutcome;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::exec::txs::{Done, Env};
use super::super::wallet::nonce::Slot;
use super::path::{self, Purpose};
use super::send::{self, Fees};
use super::sale;

/// Отправляет разрешение строителям и ждёт итога (см. шапку). Принимает: как exec/txs.rs send. Возвращает: Done; «не вошло» — без отмены.
/// Ошибки: NotApplicable — готового строителя нет, ничего не подписано; как closed/send.rs.
pub(in crate::venues::bsc_dex) async fn send(
    env: &Env,
    slot: &Slot,
    (to, data, value): (TxKind, Bytes, U256),
    cap: Option<U256>,
) -> GatewayResult<Done> {
    let ctx = &env.ctx;
    let TxKind::Call(to) = to else {
        return Err(ctx.err(ErrorCode::Internal, "разрешение без адреса контракта — не отправлено"));
    };
    let max = if path::repeated() { 1 } else { sale::misses(ctx) };
    let mut tries = 0;
    loop {
        let Some(way) = path::choose(ctx, Purpose::Sell) else {
            return Err(ctx.err(ErrorCode::NotApplicable, send::NO_APPROVAL));
        };
        let from = sale::head(env);
        let done = Box::pin(send::send(env, slot, &way, (to, data.clone(), value), (None, cap), Fees::default(), None)).await?;
        tries += 1;
        if done.chain.outcome != TxOutcome::NotIncluded || done.cancel.is_some() || tries >= max {
            return Ok(done);
        }
        let text = format!("Разрешение (approve) {to:#x} не вошло в блок: попытка {tries} из {max}, газ не потрачен — повтор");
        ctx.log(Level::Warn, "send.approve_missed", text, None).await;
        sale::next_head(env, from).await;
    }
}
