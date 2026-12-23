//! Что цепь знает об ордере Tristero (Б1 критики 23.12.2026): свободен ли nonce, прошёл ли срок с запасом и какая
//! транзакция его погасила. Окно поиска — от блока отправки до первого блока позже deadline + tristero.settle_margin_s:
//! 1) бит nonceBitmap на голове; свободен — переводов не ищем;
//! 2) использован — блок переключения делением пополам (settle::first); состояние старых блоков узел уже не хранит —
//!    остаётся всё окно;
//! 3) переводы «кошелёк → роутер» на сумму ордера в этом блоке (окне); наша — та, чей input несёт nonce ордера;
//! 4) каноническая квитанция этой транзакции; выплата — только из неё.
//!
//! Кто вызывает: recovery.rs. От чего зависит: check.rs (used), settle.rs, node, send. Настройки: tristero.settle_margin_s.
use super::{check, ledger::Marker, settle};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{ctx::Ctx, node::rpc, quote::white_state, send},
};
use alloy::rpc::types::Log;
use alloy_primitives::{B256, Bytes, U64, keccak256};
use serde::Deserialize;
use serde_json::json;

/// Транзакция, погасившая nonce ордера.
pub(super) struct Spent {
    pub(super) tx: B256,
    /// Nonce отправителя транзакции (филлера) — для карточки сделки.
    pub(super) sender_nonce: u64,
    pub(super) receipt: send::receipt::Receipt,
}

pub(super) struct Seen {
    /// Nonce ордера на голове свободен.
    pub(super) free: bool,
    /// Голова позже deadline + запас.
    pub(super) over: bool,
    pub(super) spent: Option<Spent>,
}

#[derive(Deserialize)]
struct Sent {
    input: Bytes,
    nonce: U64,
}

/// Что делает: читает состояние ордера. Ошибки: узел, не задан запас, квитанция не каноническая.
pub(super) async fn look(ctx: &Ctx, m: &Marker) -> GatewayResult<Seen> {
    let o = &m.order;
    let slot = (o.permit2, o.owner, o.nonce);
    let limit = o.q.deadline.saturating_add(ctx.int("tristero.settle_margin_s")?);
    let head = white_state::head(ctx, "latest").await?;
    let over = head.timestamp.to::<u64>() > limit;
    if !check::used(ctx, slot, &head.selector()).await? {
        return Ok(Seen { free: true, over, spent: None });
    }
    let tag = |n: u64| format!("{n:#x}");
    let tip: u64 = head.number.to();
    let end = if over {
        let late = |n| async move { white_state::head(ctx, &tag(n)).await.map(|h| h.timestamp.to::<u64>() > limit) };
        settle::first(m.start, tip, late).await?
    } else {
        tip
    };
    let probe = |n| async move { check::used(ctx, slot, &json!(tag(n))).await };
    // Архива нет — блок переключения не найти: ищем во всём окне, транзакцию по-прежнему называет nonce в input.
    let (from, to) = match settle::first(m.start, tip, probe).await {
        Ok(flip) if flip > end => return Ok(Seen { free: false, over, spent: None }),
        Ok(flip) => (flip, flip),
        Err(_) => (m.start, end),
    };
    let topics = json!([keccak256("Transfer(address,address,uint256)"), o.owner.into_word(), o.q.router.into_word()]);
    let filter = json!([{"address": o.q.src, "topics": topics, "fromBlock": tag(from), "toBlock": tag(to)}]);
    let logs: Vec<Log> = rpc::call(ctx, "eth_getLogs", filter).await?;
    for tx in settle::candidates(&logs, (o.q.src, o.owner, o.q.router, o.amount)) {
        let sent: Option<Sent> = rpc::call(ctx, "eth_getTransactionByHash", json!([tx])).await?;
        let Some(sent) = sent.filter(|t| settle::carries(&t.input, o.nonce)) else { continue };
        let lost = || ctx.err(ErrorCode::OutcomeUnknown, "квитанции исполнения ещё нет");
        let receipt = send::receipt::read(ctx, tx).await?.ok_or_else(lost)?;
        send::canonical_receipt::verify(ctx, tx, &receipt).await?;
        return Ok(Seen { free: false, over, spent: Some(Spent { tx, sender_nonce: sent.nonce.to(), receipt }) });
    }
    Ok(Seen { free: false, over, spent: None })
}
