//! Исход ордера Tristero — только цепью (суд 23.12.2026, Б1 и В1 критики): chain.rs находит транзакцию, погасившую
//! nonce ордера, settle.rs решает по списанию и выплате в ней одной. Статус API в исходе не участвует.
//! - исполнен: списана сумма ордера, выплата в той же транзакции ≥ minQuantity;
//! - не исполнен: голова позже deadline + tristero.settle_margin_s и списания ордера в окне не было (nonce свободен или
//!   погашен самим владельцем) — сделка снова продаётся;
//! - человеку (NotApplicable — ядро останавливает опрос и шлёт этот текст в Telegram, core/outcome_resolve.rs и
//!   core/restart_resolve.rs): «монеты списаны, выплаты нет», «выплата X меньше минимума Y», списана другая сумма,
//!   роутер вызван не филлером напрямую (В9), запись не сходится с поручением;
//! - ещё не решён (None) или цепь не прочитана (OutcomeUnknown) — ядро спросит снова.
//!
//! Кто вызывает: execute.rs, prior.rs, ext_source/trade.rs resolve (Venue::resolve_trade). От чего зависит: chain.rs,
//! settle.rs, ledger.rs, gateway/settlement_intent.rs. Настройки: tristero.settle_margin_s (chain.rs).
use super::{
    LABEL,
    chain::{self, Spent},
    ledger::{Marker, same},
    settle::{Verdict, payment, verdict},
};
use crate::{
    core::types::{SendMethod, TradeRequest, TradeResult, TradeStatus, TxOutcome},
    gateway::{
        errors::{ErrorCode, GatewayError, GatewayResult},
        pending::PendingRef,
        settlement_intent as intent,
    },
    venues::bsc_dex::{ctx::Ctx, exec::chain_tx, num, parts::Parts, send},
};
use alloy_primitives::U256;
use rust_decimal::Decimal;

/// Что делает: ошибка «исход неизвестен» с «чем найти» — ядро ставит паузу кошельку и выясняет.
pub(super) fn unknown(ctx: &Ctx, pend: &PendingRef, why: &str) -> GatewayError {
    ctx.err(ErrorCode::OutcomeUnknown, format!("Tristero: {why}")).pending(pend.clone())
}

/// Что делает: итог по записи. Возвращает: Some — исход решён и записан в денежный шаг; None — ещё рано.
/// Ошибки: OutcomeUnknown — цепь или учёт не прочитаны; NotApplicable — решает человек (причина в тексте).
pub(in crate::venues::bsc_dex) async fn reconcile(p: &Parts, r: TradeRequest, pend: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    let ctx = &p.ctx;
    let wait = |why: &str| unknown(ctx, pend, why);
    let human = |why: &str| ctx.err(ErrorCode::NotApplicable, format!("Tristero: {why}")).pending(pend.clone());
    let m = Marker::read(pend).ok_or_else(|| human("запись ордера не читается"))?;
    let o = &m.order;
    if ctx.chain_id() != Some(o.chain) || ctx.account.as_deref() != Some(m.account.as_str()) || r.venue != ctx.venue() {
        return Err(human("запись ордера другой сети или другого счёта"));
    }
    let db = ctx.journal.db();
    let entry = intent::load(db, &m.key).await.map_err(|_| wait("учёт недоступен"))?.ok_or_else(|| human("нет записи денежного шага"))?;
    // Решение 770: поручение узнаётся без валюты, а факт — в валюте, которой заплатил записанный ордер.
    let r = match &entry.operation {
        intent::Request::Order(s) if entry.lookup == *pend && same(s, &r) => r.paid_as(s),
        _ => return Err(human("записано другое поручение этой сделки")),
    };
    let seen = chain::look(ctx, &m).await.map_err(|e| wait(&format!("цепь не прочитана: {}", e.message)))?;
    if let Some(s) = seen.spent.as_ref().filter(|s| !s.direct) {
        return Err(human(&format!("ордер исполнен не прямым вызовом роутера филлером {} — выручку транзакции {} бот не делит", o.q.filler, s.tx)));
    }
    let paid = match &seen.spent {
        Some(s) => Some(payment(&s.receipt.logs, (o.q.src, o.q.dst), o.owner).ok_or_else(|| human("переводы в транзакции ордера не сходятся"))?),
        None => None,
    };
    let cash = |v: U256| num::to_decimal(v, m.decimals.1).map_or_else(|| v.to_string(), |d| d.normalize().to_string());
    let tx = seen.spent.as_ref().map(|s| s.tx).unwrap_or_default();
    let fill = match verdict((seen.over, seen.stray), paid, (o.amount, o.q.min_quantity)) {
        Verdict::Wait => return Ok(None),
        Verdict::NotFilled => empty(r, &m),
        Verdict::Filled(got) => {
            let spent = seen.spent.ok_or_else(|| wait("нет транзакции исполнения"))?;
            filled(r, &m, spent, got).ok_or_else(|| human("суммы исполнения не числа"))?
        }
        Verdict::NoPayout => return Err(human(&format!("монеты списаны, выплаты нет — транзакция {tx}, филлер {}", o.q.filler))),
        Verdict::Short(got) => {
            let text = format!("монеты списаны, выплата {} меньше минимума {} — транзакция {tx}", cash(got), cash(o.q.min_quantity));
            return Err(human(&text));
        }
        Verdict::OtherDebit(_) => return Err(human(&format!("списана не сумма ордера — транзакция {tx}"))),
        Verdict::Stray => return Err(human("nonce Permit2 погашен, в окне ордера есть перевод монеты роутеру без его nonce")),
    };
    if let Some(intent::Outcome::Order(old)) = entry.result.as_ref()
        && (old.trade.status != fill.trade.status || old.trade.filled_qty != fill.trade.filled_qty || old.gross_quote != fill.gross_quote)
    {
        return Err(human("записанный исход расходится с цепью"));
    }
    intent::confirm(db, &m.key, &entry, intent::Outcome::Order(Box::new(fill.clone()))).await.map_err(|_| wait("исход не записан"))?;
    db.ledger().orders.tristero.settled(&m.key);
    intent::note_gross(Some(fill.gross_quote));
    Ok(Some(fill.trade))
}

/// Что делает: итог «не исполнен» (подпись просрочена, nonce свободен).
pub(super) fn empty(r: TradeRequest, m: &Marker) -> intent::SpotFill {
    intent::SpotFill {
        trade: TradeResult {
            request: r,
            status: TradeStatus::NotFilled,
            filled_qty: Decimal::ZERO,
            avg_price: Decimal::ZERO,
            fees: vec![],
            venue_ref: m.digest.to_string(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: Some(LABEL.into()),
        },
        gross_quote: Decimal::ZERO,
    }
}

/// Что делает: итог исполненного ордера: продана вся сумма ордера, получено got валюты (газ платил филлер — 0).
/// Возвращает: None — сумма вне Decimal.
fn filled(r: TradeRequest, m: &Marker, s: Spent, got: U256) -> Option<intent::SpotFill> {
    let qty = num::to_decimal(m.order.amount, m.decimals.0).filter(|v| *v > Decimal::ZERO)?;
    let gross = num::to_decimal(got, m.decimals.1)?;
    let tracked = send::track::Tracked { outcome: TxOutcome::Included, receipt: Some(s.receipt), cancel: None, unresolved: None };
    let mut chain = chain_tx::chain_tx(s.tx, s.sender_nonce, vec![LABEL.into()], SendMethod::Single, &tracked, None);
    chain.gas_bnb = Some(Decimal::ZERO);
    Some(intent::SpotFill {
        trade: TradeResult {
            status: if qty < r.qty { TradeStatus::PartiallyFilled } else { TradeStatus::Filled },
            filled_qty: qty,
            avg_price: gross.checked_div(qty)?,
            fees: vec![],
            venue_ref: s.tx.to_string(),
            chain: Some(chain),
            finished_at: chrono::Utc::now(),
            executor: Some(LABEL.into()),
            request: r,
        },
        gross_quote: gross,
    })
}
