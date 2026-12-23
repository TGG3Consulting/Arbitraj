//! Исход ордера Tristero — только цепью, без ABI роутера (суд 23.12.2026):
//! 1) Permit2 nonceBitmap(владелец, nonce >> 8), бит nonce & 255 — использована ли подпись (ABI Permit2 —
//!    Uniswap permit2 SignatureTransfer; тот же вызов у pancakex/profile.rs unused);
//! 2) переводы ERC20 кошелька (Transfer) с блока отправки: вход ушёл ровно на сумму ордера (from = кошелёк) и выход
//!    пришёл (to = кошелёк) в той же транзакции или от филлера ордера; выход ≥ minQuantity;
//! 3) срок: голова позже deadline + tristero.settle_margin_s и nonce свободен — «не исполнен» (подпись просрочена).
//!
//! До срока и без перевода — исход не решён (None). Расхождение (nonce занят, переводов нет или выход меньше минимума
//! после срока) — «исход неизвестен» человеку. Статус API в исходе не участвует.
//! Кто вызывает: execute.rs, venue.rs (prior), resolve.rs (reconcile). От чего зависит: ledger.rs, node, send.
//! Настройки: tristero.settle_margin_s.
use super::{LABEL, ledger::{Marker, identity}, settle};
use crate::{
    core::types::{RouteMode, SendMethod, TradeRequest, TradeResult, TradeStatus, TxOutcome},
    gateway::{errors::{ErrorCode, GatewayResult}, pending::PendingRef, settlement_intent as intent},
    venues::bsc_dex::{ctx::Ctx, exec::chain_tx, node::{call::canonical, rpc}, num, parts::Parts, quote::white_state, send},
};
use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256, U256, keccak256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

alloy::sol! { function nonceBitmap(address owner, uint256 wordPos) view returns (uint256); }

/// Что делает: свободен ли unordered nonce Permit2 на блоке. Ошибки: ответ узла.
pub(super) async fn unused(ctx: &Ctx, permit2: Address, owner: Address, nonce: U256, at: &Value) -> GatewayResult<bool> {
    let w = canonical(ctx, at, permit2, nonceBitmapCall { owner, wordPos: nonce >> 8 }).await?;
    Ok(!w.bit((nonce & U256::from(255)).to::<usize>()))
}

/// Переводы токена кошелька с блока from (eth_getLogs по теме Transfer и адресу кошелька) — settle::moves.
async fn transfers(ctx: &Ctx, token: Address, owner: Address, outgoing: bool, from: u64) -> GatewayResult<Vec<settle::Move>> {
    let topic = keccak256("Transfer(address,address,uint256)");
    let me = owner.into_word();
    let topics = if outgoing { json!([topic, me]) } else { json!([topic, null, me]) };
    let logs: Vec<Log> = rpc::call(ctx, "eth_getLogs", json!([{"address": token, "topics": topics, "fromBlock": format!("{from:#x}"), "toBlock": "latest"}])).await?;
    Ok(settle::moves(&logs, token, owner, outgoing))
}

/// Что делает: итог по записи. Возвращает: Some — исход решён и записан в денежный шаг; None — ещё рано (до срока).
/// Ошибки: OutcomeUnknown с «чем найти» — запись не сходится или цепь противоречит ордеру.
pub(in crate::venues::bsc_dex) async fn reconcile(p: &Parts, r: TradeRequest, pend: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    let ctx = &p.ctx;
    let unknown = |why: &str| ctx.err(ErrorCode::OutcomeUnknown, format!("Tristero: {why}")).pending(pend.clone());
    let m = Marker::read(pend).ok_or_else(|| unknown("запись ордера не читается"))?;
    let o = &m.order;
    if ctx.chain_id() != Some(o.chain) || ctx.account.as_deref() != Some(m.account.as_str()) || r.venue != ctx.venue() {
        return Err(unknown("другая сеть или счёт"));
    }
    let db = ctx.journal.db();
    let entry = intent::load(db, &m.key).await.map_err(|_| unknown("журнал шага недоступен"))?.ok_or_else(|| unknown("нет записи шага"))?;
    if entry.lookup != *pend {
        return Err(unknown("запись шага другая"));
    }
    let h = white_state::head(ctx, "latest").await.map_err(|_| unknown("нет головы узла"))?;
    let margin = ctx.int("tristero.settle_margin_s").map_err(|_| unknown("не задана tristero.settle_margin_s"))?;
    let over = h.timestamp.to::<u64>() > o.q.deadline.saturating_add(margin);
    let free = unused(ctx, o.permit2, o.owner, o.nonce, &h.selector()).await.map_err(|_| unknown("nonceBitmap не прочитан"))?;
    let (out, inn) = tokio::try_join!(transfers(ctx, o.q.src, o.owner, true, m.start), transfers(ctx, o.q.dst, o.owner, false, m.start))
        .map_err(|_| unknown("переводы кошелька не прочитаны"))?;
    let fill = match settle::verdict(free, over, settle::credited(&out, &inn, o.amount, o.q.filler), o.q.min_quantity) {
        settle::Verdict::Filled(tx, got) => paid_result(ctx, r, &m, tx, got).await.map_err(|_| unknown("квитанция исполнения не подтверждена"))?,
        settle::Verdict::NotFilled => empty(r, m.digest),
        settle::Verdict::Wait => return Ok(None),
        settle::Verdict::Conflict(why) => return Err(unknown(why)),
    };
    if let Some(intent::Outcome::Order(old)) = entry.result.as_ref()
        && (old.trade.status != fill.trade.status || old.trade.filled_qty != fill.trade.filled_qty || old.gross_quote != fill.gross_quote)
    {
        return Err(unknown("записанный исход расходится с цепью"));
    }
    intent::confirm(db, &m.key, &entry, intent::Outcome::Order(Box::new(fill.clone()))).await.map_err(|_| unknown("исход не записан"))?;
    intent::note_gross(Some(fill.gross_quote));
    Ok(Some(fill.trade))
}

fn empty(r: TradeRequest, id: B256) -> intent::SpotFill {
    intent::SpotFill {
        trade: TradeResult { request: r, status: TradeStatus::NotFilled, filled_qty: Decimal::ZERO, avg_price: Decimal::ZERO,
            fees: vec![], venue_ref: id.to_string(), chain: None, finished_at: chrono::Utc::now(), executor: Some(LABEL.into()) },
        gross_quote: Decimal::ZERO,
    }
}

/// Что делает: итог исполненного ордера: продано amount монеты, получено got валюты (газ платил филлер — 0).
async fn paid_result(ctx: &Ctx, r: TradeRequest, m: &Marker, tx: B256, got: U256) -> GatewayResult<intent::SpotFill> {
    let bad = || ctx.err(ErrorCode::OutcomeUnknown, "Tristero: квитанция перевода не каноническая");
    let receipt = send::receipt::read(ctx, tx).await?.ok_or_else(bad)?;
    send::canonical_receipt::verify(ctx, tx, &receipt).await?;
    let nonce: Option<Value> = rpc::call(ctx, "eth_getTransactionByHash", json!([tx])).await?;
    let n = nonce.as_ref().and_then(|v| v["nonce"].as_str()).and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()).ok_or_else(bad)?;
    let qty = num::to_decimal(m.order.amount, m.decimals.0).filter(|v| *v > Decimal::ZERO).ok_or_else(bad)?;
    let gross = num::to_decimal(got, m.decimals.1).ok_or_else(bad)?;
    let tracked = send::track::Tracked { outcome: TxOutcome::Included, receipt: Some(receipt), cancel: None, unresolved: None };
    let mut chain = chain_tx::chain_tx(tx, n, vec![LABEL.into()], SendMethod::Single, &tracked, None);
    chain.gas_bnb = Some(Decimal::ZERO);
    Ok(intent::SpotFill {
        trade: TradeResult { status: if qty < r.qty { TradeStatus::PartiallyFilled } else { TradeStatus::Filled }, filled_qty: qty,
            avg_price: gross.checked_div(qty).ok_or_else(bad)?, fees: vec![], venue_ref: tx.to_string(), chain: Some(chain),
            finished_at: chrono::Utc::now(), executor: Some(LABEL.into()), request: r },
        gross_quote: gross,
    })
}

/// Что делает: до новой сделки по маршруту Tristero — исход уже записанного шага. Возвращает: None — записи нет.
/// Ошибки: OutcomeUnknown — запись есть, исход ещё не решён.
pub(in crate::venues::bsc_dex) async fn prior(p: &Parts, r: &TradeRequest) -> GatewayResult<Option<TradeResult>> {
    let ctx = &p.ctx;
    if !matches!(r.route.as_ref().map(|x| x.mode), Some(RouteMode::Tristero(_))) {
        return Ok(None);
    }
    let Some(key) = identity(ctx, r) else { return Ok(None) };
    let Some(entry) = intent::load(ctx.journal.db(), &key).await.map_err(|e| ctx.err(ErrorCode::OutcomeUnknown, e))?
        .filter(|e| e.lookup.parse.as_ref().is_some_and(|v| v.get("tristero").is_some()))
    else {
        return Ok(None);
    };
    reconcile(p, r.clone(), &entry.lookup).await?.map(Some).ok_or_else(|| {
        ctx.err(ErrorCode::OutcomeUnknown, "Tristero: ожидается исход ранее опубликованного ордера").pending(entry.lookup)
    })
}
