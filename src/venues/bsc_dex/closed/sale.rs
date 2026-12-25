//! Файл: venues/bsc_dex/closed/sale.rs
//! Что делает: решение 670 — закрытая продажа монеты в Ethereum повторяется каждый блок, пока цена не хуже допустимой. Не вошла — газа нет,
//! nonce свободен; новая попытка собирается заново по живым пулам: свежий выход, свежий минимум. Цена стала хуже допустимой, пулы
//! отстали, узел молчит, готового строителя нет — ошибка уходит ядру, как у любой продажи: там новая котировка и правила сделки.
//! - Между попытками место в очереди кошелька отдано: другие продажи этого кошелька встают вперёд.
//! - Все строители отказали сразу — следующая попытка после новой головы, а не в тот же блок.
//! - Каждый невход — строка журнала send.sell_missed: попытка, секунды, блоки. Прошло send.sell_miss_notice_blocks блоков (не задана —
//!   5) — событие человеку, и дальше с тем же шагом. Счёт переживает возврат в ядро (gateway/closed_sale.rs).
//! - Перестройка цепи: прежняя попытка могла войти позже. Тогда её nonce занят, следующая это увидит (closed/track.rs) — и исход уходит
//!   ядру «неизвестен» с данными той попытки: оно найдёт квитанцию и засчитает продажу.
//!
//! Покупки, круги, обмен выручки и другие сети — одна попытка, как раньше.
//! Кто вызывает: exec/trade.rs (repeat), closed/send.rs (tip, blocks, remember). От чего зависит: closed/builders.rs, exec/{txs,
//! swap_ctx, restart_row}.rs, gateway/closed_sale.rs. Настройки: send.sell_tip_gwei, send.sell_target_blocks,
//! send.sell_miss_notice_blocks [площадка].

use std::cell::RefCell;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use alloy_primitives::B256;

use crate::core::types::{ChainTx, Side, TradeRequest, TradeResult, TxOutcome};
use crate::gateway::closed_sale;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::pending::PendingRef;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::txs::Env;
use super::super::exec::{restart_row, swap_ctx};
use super::super::num;
use super::super::quote::gas_base;
use super::builders;
use super::path::Purpose;

/// send.sell_miss_notice_blocks не задана.
const NOTICE: u64 = 5;
/// Новой головы нет дольше — попытка всё равно идёт: молчание узла назовёт она сама.
const HEAD_WAIT: Duration = Duration::from_secs(30);

tokio::task_local! {
    /// Попытки этой продажи, которые не вошли: факт транзакции и «чем найти».
    static MISSED: RefCell<Vec<(ChainTx, PendingRef)>>;
}

/// Продажа до результата (см. шапку); прочее — одна попытка. Принимает: окружение, запрос, сборку и отправку одной попытки.
/// Возвращает и ошибки: как у попытки; OutcomeUnknown — вошла прежняя попытка.
pub async fn repeat<F>(env: &Env, req: TradeRequest, once: impl Fn(TradeRequest) -> F) -> GatewayResult<TradeResult>
where
    F: Future<Output = GatewayResult<TradeResult>>,
{
    if req.side != Side::Sell || !req.exit_position || !builders::here(&env.ctx) {
        return once(req).await;
    }
    MISSED.scope(RefCell::default(), attempts(env, req, once)).await
}

async fn attempts<F>(env: &Env, req: TradeRequest, once: impl Fn(TradeRequest) -> F) -> GatewayResult<TradeResult>
where
    F: Future<Output = GatewayResult<TradeResult>>,
{
    loop {
        let from = head(env);
        let e = match once(req.clone()).await {
            Ok(r) => {
                closed_sale::done(&req.deal_id);
                return Ok(r);
            }
            Err(e) => e,
        };
        if let Some(e) = landed(&env.ctx, &e) {
            return Err(e);
        }
        let free = e.tx.as_ref().is_some_and(|t| t.outcome == TxOutcome::NotIncluded && t.cancel_hash.is_none());
        if e.code != ErrorCode::TxNotIncluded || !free {
            return Err(e);
        }
        told(env, &req, from).await;
        let mut heads = env.heads.watch();
        while head(env) <= from {
            if !matches!(tokio::time::timeout(HEAD_WAIT, heads.changed()).await, Ok(Ok(()))) {
                break;
            }
        }
    }
}

fn head(env: &Env) -> u64 {
    env.heads.latest().map_or(0, |h| h.number)
}

/// Журнал невхода и событие после порога. Ошибок нет.
async fn told(env: &Env, req: &TradeRequest, from: u64) {
    let ctx = &env.ctx;
    let every = ctx.int("send.sell_miss_notice_blocks").unwrap_or(NOTICE).max(1);
    let was = closed_sale::last(&req.deal_id);
    let n = closed_sale::missed(&req.deal_id, from, head(env));
    let text = format!(
        "Продажа {} {} (сделка {}) не вошла: попыток {}, ждём {} с ({} блоков) — газ не потрачен, монета на кошельке; следующая попытка \
         со свежей ценой сразу",
        req.qty, req.asset.ticker, req.deal_id, n.tries, n.secs, n.blocks
    );
    ctx.log(Level::Warn, "send.sell_missed", text.clone(), None).await;
    if n.blocks / every > was / every {
        env.stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "send.sell_missed".into(), text });
    }
}

/// Попытка не вошла: запомнить, чем её найти, если блок перестроят. Вне продажи — ничего. Ошибок нет.
pub fn remember(chain: &ChainTx) {
    let Some(sc) = restart_row::context() else {
        return;
    };
    let sc = swap_ctx::SwapCtx { chain: Some(chain.clone()), cancels: Some(Vec::new()), ..sc };
    let pend = PendingRef {
        venue_ref: Some(chain.hash.to_string()),
        nonce: Some(chain.nonce),
        parse: serde_json::to_value(sc).ok(),
        ..PendingRef::default()
    };
    let _ = MISSED.try_with(|m| m.borrow_mut().push((chain.clone(), pend)));
}

/// Nonce попытки занят нашей же прежней попыткой: исход — у неё. None — нет. Ошибок нет.
fn landed(ctx: &Ctx, e: &GatewayError) -> Option<GatewayError> {
    let hash: B256 = e.tx.as_ref()?.cancel_hash?;
    let (chain, pend) = MISSED.with(|m| m.borrow().iter().find(|(c, _)| c.hash == hash).cloned())?;
    let why = format!("прежняя попытка продажи {hash} вошла после перестройки цепи — исход по её квитанции");
    Some(ctx.err(ErrorCode::OutcomeUnknown, why).with_tx(chain).pending(pend))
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
