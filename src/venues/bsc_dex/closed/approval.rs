//! Файл: venues/bsc_dex/closed/approval.rs
//! Что делает: решение 730 — разрешение (approve) перед обменом в Ethereum уходит строителям, как сам обмен: открытым каналом его видно до
//! блока, и чужой бот узнаёт, какой кошелёк какую монету сейчас продаст или купит.
//! - Строители, чаевые и число целевых блоков — как у закрытой продажи: своей прибыли у разрешения нет, а место в блоке нужно.
//! - Не вошло — газа нет, nonce свободен. Под одним местом в очереди кошелька разрешение отправляется один раз (send): второй раз подряд
//!   держал бы очередь, а в ней ждут продажи других сделок. Повторяют те, кто место уже отдал: продажу сделки — closed/sale.rs repeat,
//!   покупку и прочие обмены — repeat здесь. Обмен собирается заново: свежая верификация, свежие минимумы.
//! - Повторяется только невошедшее разрешение. Невошедшая покупка — по-прежнему одна попытка.
//! - Разрешение заранее (решение 476) и круг не повторяются: первое выдаст сама продажа, а круг к следующему блоку считается заново ядром.
//! - Готового строителя нет — отказ до подписи: в открытый канал разрешение не уходит. Отзыв (цель Revoke) обмена не предваряет и идёт
//!   открытым, как раньше.
//!
//! Кто вызывает: exec/txs.rs send_with_gas (send: цель Approve в Ethereum — покупка, продажа, круг, разрешения заранее), closed/sale.rs
//! repeat (repeat). От чего зависит: closed/{path, sale, send}.rs. Настройки: send.sell_misses_max; через sale.rs —
//! send.sell_tip_gwei, send.sell_target_blocks.

use std::cell::Cell;
use std::future::Future;

use alloy_primitives::{Bytes, TxKind, U256};

use crate::core::types::{TradeRequest, TradeResult, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::exec::txs::{Done, Env};
use super::super::wallet::nonce::Slot;
use super::path::{self, Purpose};
use super::send::{self, Fees};
use super::sale;

tokio::task_local! {
    /// Попытка обмена кончилась на разрешении, которое не вошло в блок.
    static MISSED: Cell<bool>;
}

/// Отправляет разрешение строителям один раз и ждёт итога (см. шапку). Принимает: как exec/txs.rs send. Возвращает: Done; «не вошло» —
/// без отмены. Ошибки: NotApplicable — готового строителя нет, ничего не подписано; как closed/send.rs.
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
    let Some(way) = path::choose(ctx, Purpose::Sell) else {
        return Err(ctx.err(ErrorCode::NotApplicable, send::NO_APPROVAL));
    };
    let done = Box::pin(send::send(env, slot, &way, (to, data, value), (None, cap), Fees::default(), None)).await?;
    if done.chain.outcome == TxOutcome::NotIncluded && done.cancel.is_none() {
        // Вне repeat (продажа сделки, круг, заранее) отметки нет — и не нужна.
        let _ = MISSED.try_with(|m| m.set(true));
        let text = format!("Разрешение (approve) {to:#x} не вошло в блок — газ не потрачен");
        ctx.log(Level::Warn, "send.approve_missed", text, None).await;
    }
    Ok(done)
}

/// Обмен, который не выход сделки (покупка, продажа без выхода): не вошло его разрешение — новая попытка после новой головы, всего до
/// send.sell_misses_max. Место в очереди кошелька берёт и отдаёт сама попытка, поэтому между ними продажи этого кошелька проходят вперёд.
/// Принимает: окружение, запрос, сборку и отправку одной попытки. Возвращает и ошибки: как у попытки; газ вошедших разрешений — все попытки.
pub(super) async fn repeat<F>(env: &Env, req: TradeRequest, once: impl Fn(TradeRequest) -> F) -> GatewayResult<TradeResult>
where
    F: Future<Output = GatewayResult<TradeResult>>,
{
    let max = sale::misses(&env.ctx);
    let (mut tries, mut spent) = (0, None);
    loop {
        let from = sale::head(env);
        let one = Box::pin(once(req.clone()));
        let (out, missed) = MISSED.scope(Cell::new(false), async move { (one.await, MISSED.with(Cell::get)) }).await;
        tries += 1;
        match sale::paid(out, spent) {
            Err(e) if missed && e.code == ErrorCode::TxNotIncluded && tries < max => spent = e.approve_gas(),
            out => return out,
        }
        sale::next_head(env, from).await;
    }
}
