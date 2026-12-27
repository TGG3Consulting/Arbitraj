//! Файл: venues/bsc_dex/closed/sale.rs
//! Что делает: решение 670 — закрытая продажа монеты в Ethereum повторяется каждый блок, пока цена не хуже допустимой. Не вошла — газа нет,
//! nonce свободен; новая попытка собирается заново по живым пулам: свежий выход, свежий минимум. Цена стала хуже допустимой, пулы
//! отстали, узел молчит, готового строителя нет — ошибка уходит ядру, как у любой продажи: там новая котировка и правила сделки.
//! - Не вошла send.sell_misses_max раз подряд (не задана — 3) — продажа возвращается ядру: монету ждут и другие сделки, а ход продажи
//!   держит эта (core/sell_turn.rs). Ядро берёт новую котировку и продаёт снова (core/closed_wait.rs).
//! - Человек просит забрать монету — следующей попытки нет, и после отката тоже: продажа — ядру (gateway/closed_sale.rs ask).
//! - Между попытками место в очереди кошелька отдано: другие продажи этого кошелька встают вперёд. Следующая попытка — после новой
//!   головы, даже если все строители отказали сразу.
//! - Перестройка цепи: прежняя попытка могла войти позже. Nonce новой тот же — вместе они войти не могут: следующая увидит его занятым
//!   (landed). Nonce новой больше (его заняла другая операция или сама прежняя попытка) — до подписи читаются квитанции прежних
//!   (earlier). Нашлась — исход уходит ядру «неизвестен» с данными той попытки: оно засчитает продажу.
//!
//! Покупки, круги, обмен выручки и другие сети — одна попытка, как раньше; не вошло разрешение перед обменом — closed/approval.rs repeat.
//! Кто вызывает: exec/trade.rs (repeat), closed/send.rs (tip, blocks, earlier, ask), closed/signed.rs (back, given, noted),
//! closed/approval.rs (misses, head, next_head, paid). От чего зависит: closed/{approval, builders}.rs, exec/{txs, swap_ctx, restart_row, chain_tx}.rs, send/receipt.rs, gateway/{closed_sale, closed_past, reverted}.rs.
//! Настройки: send.sell_misses_max, send.sell_tip_gwei, send.sell_target_blocks [площадка].

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use alloy_primitives::{B256, U64};
use rust_decimal::Decimal;

use crate::core::types::{ChainTx, RouteMode, SendMethod, Side, TradeRequest, TradeResult, TxOutcome};
use crate::gateway::closed_past::{self, Past};
use crate::gateway::closed_sale::{self, Why};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::txs::Env;
use super::super::exec::{chain_tx, restart_row, swap_ctx};
use super::super::num;
use super::super::quote::gas_base;
use super::super::send::{receipt, track_util::Tracked};
use super::super::wallet::closed_row::Ask;
use super::path::Purpose;
use super::{approval, builders};

/// send.sell_misses_max не задана.
const MISSES: u64 = 3;
/// Новой головы нет дольше — попытка всё равно идёт: молчание узла назовёт она сама.
const HEAD_WAIT: Duration = Duration::from_secs(30);

/// Продажа сделки — выход из монеты: её повторяют, забирают и засчитывают после перестройки цепи. Ошибок нет.
pub fn exit(req: &TradeRequest) -> bool {
    req.side == Side::Sell && req.exit_position
}

/// Продажа до результата (см. шапку); прочее — одна попытка, а не вошло разрешение перед обменом — ещё (closed/approval.rs repeat). Принимает: окружение, запрос, сборку и отправку одной попытки.
/// Возвращает и ошибки: как у попытки; OutcomeUnknown — вошла прежняя попытка; QueueHalted — вернуть ядру (closed_sale take).
pub async fn repeat<F>(env: &Env, req: TradeRequest, once: impl Fn(TradeRequest) -> F) -> GatewayResult<TradeResult>
where
    F: Future<Output = GatewayResult<TradeResult>>,
{
    if !builders::here(&env.ctx) {
        return once(req).await;
    }
    if !exit(&req) {
        return approval::repeat(env, req, once).await;
    }
    let ctx = &env.ctx;
    let _busy = closed_sale::start(&req.deal_id);
    let max = misses(ctx);
    let (mut row, mut spent) = (0, None);
    loop {
        if closed_sale::asked(&req.deal_id) {
            return Err(back(ctx, &req, "её забирает человек").with_approve_gas(spent));
        }
        let from = head(env);
        // Газ разрешений прежних попыток: их обмен не вошёл, а разрешение осталось в блоке — он в затратах сделки (решение 730).
        let e = match paid(once(req.clone()).await, spent) {
            Ok(r) => {
                closed_sale::done(&req.deal_id);
                return Ok(r);
            }
            Err(e) => e,
        };
        spent = e.approve_gas();
        if let Some(e) = landed(ctx, &req, &e) {
            return Err(e.with_approve_gas(spent));
        }
        let free = e.tx.as_ref().is_some_and(|t| t.outcome == TxOutcome::NotIncluded && t.cancel_hash.is_none());
        if e.code != ErrorCode::TxNotIncluded || !free {
            // Не ушло, nonce заняла другая наша транзакция или обмен откатился, а человек просит монету — отдать, а не продавать дальше.
            let kept = e.is_reverted() || if e.tx.is_none() { e.code != ErrorCode::OutcomeUnknown } else { e.code == ErrorCode::TxNotIncluded };
            return Err(if kept && closed_sale::asked(&req.deal_id) { given(ctx, &req, e) } else { e });
        }
        noted(env, &req, from).await;
        row += 1;
        if row >= max {
            return Err(back(ctx, &req, &format!("не вошла {row} раз подряд, газ не потрачен")).with_approve_gas(spent));
        }
    }
}

/// Сколько невходов подряд терпеть: send.sell_misses_max. Ошибок нет: не задана — MISSES.
pub fn misses(ctx: &Ctx) -> u64 {
    ctx.int("send.sell_misses_max").unwrap_or(MISSES).max(1)
}

/// Добавляет к итогу попытки газ разрешений прежних попыток. Ошибок своих нет.
pub(super) fn paid(r: GatewayResult<TradeResult>, spent: Option<Decimal>) -> GatewayResult<TradeResult> {
    let Some(before) = spent else {
        return r;
    };
    match r {
        Ok(mut t) => {
            if let Some(c) = t.chain.as_mut() {
                c.approve_gas_bnb = Some(before + c.approve_gas_bnb.unwrap_or_default());
            }
            Ok(t)
        }
        Err(e) => {
            let all = before + e.approve_gas().unwrap_or_default();
            Err(e.with_approve_gas(Some(all)))
        }
    }
}

/// Продажа возвращается ядру: ничего в полёте нет, монета на кошельке. Ошибок нет.
pub fn back(ctx: &Ctx, req: &TradeRequest, why: &str) -> GatewayError {
    closed_sale::hand(&req.deal_id, Why::Missed);
    ctx.err(ErrorCode::QueueHalted, format!("закрытая продажа возвращена ядру: {why}"))
}

/// То же по просьбе человека после попытки `e`: её факт (откат или nonce занят другой) и газ уходят с ней — в затраты сделки. Ошибок нет.
pub fn given(ctx: &Ctx, req: &TradeRequest, e: GatewayError) -> GatewayError {
    let reverted = e.is_reverted();
    let out = GatewayError { approve_gas_bnb: e.approve_gas_bnb, tx: e.tx, ..back(ctx, req, "её забирает человек") };
    if reverted { out.swap_reverted() } else { out }
}

pub fn head(env: &Env) -> u64 {
    env.heads.latest().map_or(0, |h| h.number)
}

/// Журнал невхода и ожидание головы новее `from`: в тот же блок вторая попытка не идёт. Событие человеку — у ядра. Ошибок нет.
pub async fn noted(env: &Env, req: &TradeRequest, from: u64) {
    let n = closed_sale::missed(&req.deal_id, from, head(env));
    let text = format!(
        "Продажа {} {} (сделка {}) не вошла: попыток {}, ждём {} с ({} блоков) — газ не потрачен, монета на кошельке",
        req.qty, req.asset.ticker, req.deal_id, n.tries, n.secs, n.blocks
    );
    env.ctx.log(Level::Warn, "send.sell_missed", text, None).await;
    next_head(env, from).await;
}

/// Ждёт голову новее `from`, не дольше HEAD_WAIT. Ошибок нет.
pub async fn next_head(env: &Env, from: u64) {
    let mut heads = env.heads.watch();
    while head(env) <= from {
        if !matches!(tokio::time::timeout(HEAD_WAIT, heads.changed()).await, Ok(Ok(()))) {
            break;
        }
    }
}

/// Вошла прежняя попытка `p`: исход — у неё. Ошибок нет.
fn found(ctx: &Ctx, p: Past) -> GatewayError {
    let why = format!("прежняя попытка продажи {} вошла после перестройки цепи — исход по её квитанции", p.hash);
    let e = ctx.err(ErrorCode::OutcomeUnknown, why);
    match swap_ctx::SwapCtx::of(&p.pend).and_then(|c| c.chain) {
        Some(chain) => e.with_tx(chain).pending(p.pend),
        None => e.pending(p.pend),
    }
}

/// Nonce попытки занят прежней попыткой этой сделки. None — нет. Ошибок нет.
fn landed(ctx: &Ctx, req: &TradeRequest, e: &GatewayError) -> Option<GatewayError> {
    let hash: B256 = e.tx.as_ref()?.cancel_hash?;
    let p = closed_past::past(&req.deal_id).into_iter().find(|p| p.hash == hash)?;
    Some(found(ctx, p))
}

/// До подписи: не вошла ли прежняя попытка этой сделки с меньшим nonce (см. шапку). Nonce тот же — запросов нет. Ошибки:
/// OutcomeUnknown — вошла; узел — ничего не подписано.
pub async fn earlier(ctx: &Ctx, req: &TradeRequest, nonce: u64) -> GatewayResult<()> {
    if !exit(req) {
        return Ok(());
    }
    for p in closed_past::past(&req.deal_id).into_iter().filter(|p| p.nonce < nonce) {
        if receipt::read(ctx, p.hash).await?.is_some_and(|r| r.status == U64::from(1u8)) {
            return Err(found(ctx, p));
        }
    }
    Ok(())
}

/// Запрос и «чем найти» попытки, если она войдёт позже. None — не продажа сделки. Ошибок нет.
pub fn ask(req: &TradeRequest, (hash, nonce): (B256, u64), channels: &[String]) -> Option<Box<Ask>> {
    if !exit(req) {
        return None;
    }
    let t = Tracked::bare(TxOutcome::NotIncluded, None);
    let chain: ChainTx = chain_tx::chain_tx(hash, nonce, channels.to_vec(), SendMethod::Bundle, &t, None);
    let sc = swap_ctx::SwapCtx { chain: Some(chain.clone()), cancels: Some(Vec::new()), ..restart_row::context()? };
    let mut pend = swap_ctx::seed(&chain, None);
    pend.parse = serde_json::to_value(sc).ok();
    let mut req = req.clone();
    // Разбору своего обмена нужен вид маршрута, а не его шаги: запись живёт до окончательного блока, а их бывает много.
    if let Some(r) = req.route.as_mut().filter(|r| matches!(r.mode, RouteMode::Graph | RouteMode::Smart)) {
        r.legs.clear();
    }
    Some(Box::new(Ask { req: serde_json::to_string(&req).ok()?, pend: serde_json::to_string(&pend).ok()? }))
}

/// Чаевые продажи за газ, wei. Не заданы — None (нижние) и одно событие за запуск. Ошибок нет: не выше нижних — тоже None.
pub fn tip(env: &Env) -> Option<u128> {
    static SAID: AtomicBool = AtomicBool::new(false);
    let ctx = &env.ctx;
    let Ok(gwei) = ctx.dec("send.sell_tip_gwei") else {
        if !SAID.swap(true, Ordering::Relaxed) {
            let text = "Чаевые продажи не заданы (send.sell_tip_gwei) — закрытые продажи Ethereum идут с нижними".to_string();
            env.stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "send.sell_tip_unset".into(), text });
        }
        return None;
    };
    let tip = num::to_units(gwei, 9).and_then(|v| u128::try_from(v).ok())?;
    let floor = gas_base::tip_wei(ctx).ok()?;
    (tip > floor).then_some(tip)
}

/// На сколько блоков подряд целится подпись: у продажи — send.sell_target_blocks. Ошибок нет: не задана — `max`.
pub fn blocks(ctx: &Ctx, purpose: Purpose, max: u64) -> u64 {
    match purpose {
        Purpose::Sell => ctx.int("send.sell_target_blocks").ok().filter(|n| *n > 0).unwrap_or(max),
        _ => max,
    }
}
