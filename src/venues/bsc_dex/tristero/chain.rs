//! Что цепь знает об ордере Tristero (Б1 критики 23.12.2026): свободен ли nonce, прошёл ли срок с запасом и какая
//! транзакция его погасила. Окно поиска — от блока отправки до первого блока позже deadline + tristero.settle_margin_s:
//! 1) бит nonceBitmap на голове; свободен — переводов не ищем;
//! 2) использован — блок переключения делением пополам (settle::first), в нём перевод «кошелёк → роутер» на сумму
//!    ордера; наша транзакция — та, чей input несёт nonce ордера;
//! 3) в этом блоке её нет или старое состояние узел не хранит — то же во всём окне; перевод на ту же сумму без нашего
//!    nonce — stray (решает человек), переводов нет совсем — nonce погашен не исполнением;
//! 4) каноническая квитанция; выплата — только из неё; прямой ли это вызов роутера филлером — settle::direct (В9).
//!
//! Кто вызывает: recovery.rs. От чего зависит: check.rs (used), settle.rs, node, send. Настройки: tristero.settle_margin_s.
use super::{check, ledger::Marker, settle};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{ctx::Ctx, node::rpc, quote::white_state, send},
};
use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256, Bytes, U64, keccak256};
use serde::Deserialize;
use serde_json::json;

/// Транзакция, погасившая nonce ордера.
pub(super) struct Spent {
    pub(super) tx: B256,
    /// Nonce отправителя транзакции (филлера) — для карточки сделки.
    pub(super) sender_nonce: u64,
    pub(super) receipt: send::receipt::Receipt,
    /// Филлер ордера сам вызвал роутер.
    pub(super) direct: bool,
}

pub(super) struct Seen {
    /// Голова позже deadline + запас.
    pub(super) over: bool,
    /// В окне есть перевод роутеру на сумму ордера без его nonce.
    pub(super) stray: bool,
    pub(super) spent: Option<Spent>,
}

#[derive(Deserialize)]
struct Sent {
    from: Address,
    to: Option<Address>,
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
        return Ok(Seen { over, stray: false, spent: None });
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
    // Блок переключения; старого состояния узел не хранит или бит погашен позже окна — только всё окно.
    let flip = settle::first(m.start, tip, probe).await.ok().filter(|n| *n <= end);
    let mut stray = false;
    for (from, to) in flip.map(|n| (n, n)).into_iter().chain([(m.start, end)]) {
        let (spent, other) = find(ctx, m, (from, to)).await?;
        if spent.is_some() {
            return Ok(Seen { over, stray: false, spent });
        }
        stray = other;
    }
    Ok(Seen { over, stray, spent: None })
}

/// Что делает: транзакция ордера среди переводов «кошелёк → роутер» на его сумму в блоках [from, to]. Возвращает:
/// (транзакция, есть ли такие переводы без nonce ордера). Ошибки: узел, квитанция не каноническая.
async fn find(ctx: &Ctx, m: &Marker, (from, to): (u64, u64)) -> GatewayResult<(Option<Spent>, bool)> {
    let o = &m.order;
    let topics = json!([keccak256("Transfer(address,address,uint256)"), o.owner.into_word(), o.q.router.into_word()]);
    let filter = json!([{"address": o.q.src, "topics": topics, "fromBlock": format!("{from:#x}"), "toBlock": format!("{to:#x}")}]);
    let logs: Vec<Log> = rpc::call(ctx, "eth_getLogs", filter).await?;
    let found = settle::candidates(&logs, (o.q.src, o.owner, o.q.router, o.amount));
    for tx in &found {
        let sent: Option<Sent> = rpc::call(ctx, "eth_getTransactionByHash", json!([tx])).await?;
        let Some(sent) = sent.filter(|t| settle::carries(&t.input, o.nonce)) else { continue };
        let lost = || ctx.err(ErrorCode::OutcomeUnknown, "квитанции исполнения ещё нет");
        let receipt = send::receipt::read(ctx, *tx).await?.ok_or_else(lost)?;
        send::canonical_receipt::verify(ctx, *tx, &receipt).await?;
        let direct = settle::direct((sent.from, sent.to), (o.q.filler, o.q.router));
        return Ok((Some(Spent { tx: *tx, sender_nonce: sent.nonce.to(), receipt, direct }), false));
    }
    Ok((None, !found.is_empty()))
}
