//! Файл: venues/bsc_dex/closed/late.rs
//! Что делает: решение 627 — невход закрытой транзакции, выясненный позже слежения: после перезапуска, молчания узла или
//! прерванной отправки. Последний целевой блок записан до отправки (wallet/closed_row.rs). Невход доказан, когда верно всё:
//! голова выше этого блока, квитанции нет, узел не знает транзакцию в блоке, nonce на этой голове свободен. Тогда очередь
//! кошелька снимается сама, а сделка получает TxNotIncluded с меткой «бандл истёк» (gateway/expired.rs) — ядро считает её
//! окончательной, человеку она не уходит. Не доказан — прежний порядок: ждать, по сроку — человек.
//! Другие сети и обычные отправки: закрытой строки нет — ответ «не доказано», без запросов к узлу.
//! Кто вызывает: resolve_single.rs (trade), wallet/auto_release.rs (freed), closed/send.rs (note).
//! От чего зависит: wallet/{closed_row, queue_ref, queue_store}.rs, send/receipt.rs, node/{rpc, call}.rs, closed/watch.rs.
//! Настройки: feed.stale_after_ms (свежесть головы).

use alloy_primitives::{Address, B256, U64};
use serde_json::json;

use crate::core::types::{DexAccountId, SendMethod, TradeResult, TxOutcome, WalletQueue};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::swap_ctx::SwapCtx;
use super::super::exec::{chain_tx, result, swap_rebuild};
use super::super::node::{call::block_tag, heads::Heads, rpc};
use super::super::parts::Parts;
use super::super::send::{receipt, stats::Stats, track_util::Tracked};
use super::super::wallet::closed_row::{self, Miss};
use super::super::wallet::{queue_ref::QueueRef, queue_stall, queue_store, signer};
use super::{builders, watch};

/// Доказан ли невход (см. шапку). Принимает: окружение, головы, кошелёк, (nonce, хеш). Возвращает: запись невхода или None.
/// Ошибки: узел, StaleData — спросить ещё.
async fn proven(ctx: &Ctx, heads: &Heads, from: Address, (nonce, hash): (u64, B256)) -> GatewayResult<Option<Miss>> {
    if !builders::here(ctx) {
        return Ok(None);
    }
    let Some((miss, known)) = closed_row::load(ctx).await.and_then(|r| closed_row::find(&r, nonce, hash)) else {
        return Ok(None);
    };
    let head = heads.fresh(ctx)?.number;
    if head <= miss.last || receipt::read(ctx, hash).await?.is_some() || receipt::in_block(ctx, &[hash]).await? {
        return Ok(None);
    }
    // Уже доказанный невход: nonce мог занять следующий обмен — на вывод это не влияет.
    if !known {
        let n: U64 = rpc::call(ctx, "eth_getTransactionCount", json!([from, block_tag(head)])).await?;
        if n.to::<u64>() > nonce {
            return Ok(None);
        }
    }
    Ok(Some(miss))
}

/// Доказан ли невход этой закрытой транзакции (решение 770: кнопка «Обмена не было», wallet/left.rs). Очередь и записи не трогает. Ошибки: как у proven.
pub async fn missed(p: &Parts, from: Address, at: (u64, B256)) -> GatewayResult<bool> {
    Ok(proven(&p.ctx, &p.heads, from, at).await?.is_some())
}

/// Невход записан и под наблюдением до окончательности блока (closed/watch.rs). Ошибок нет: ключ кошелька не читается —
/// запись журнала.
pub async fn note(ctx: &Ctx, heads: &Heads, stats: &Stats, queue: QueueRef, miss: Miss) {
    match ctx.wallet() {
        Ok(w) => {
            closed_row::missed(ctx, &w.queue_key, miss.clone());
            watch::spawn(ctx.clone(), heads.clone(), stats.clone(), queue, w.queue_key, miss);
        }
        Err(e) => {
            let text = format!("Невход {} не взят под наблюдение: {}", miss.hash, e.message);
            ctx.log(Level::Error, "send.closed_watch", text, None).await;
        }
    }
}

/// Снимает остановленную очередь, если её транзакция — закрытая и невход доказан. Возвращает: снята ли. Ошибок нет.
pub async fn freed(ctx: &Ctx, heads: &Heads, stats: &Stats, queue: &QueueRef, from: Address, at: (u64, B256)) -> bool {
    let Ok(Some(miss)) = proven(ctx, heads, from, at).await else {
        return false;
    };
    let done = free(ctx, stats, queue, &miss).await;
    note(ctx, heads, stats, queue.clone(), miss).await;
    done
}

/// Очередь стоит с этой транзакцией — свободна: SQLite, журнал, событие ядру. Под замком очереди. Ошибок нет.
async fn free(ctx: &Ctx, stats: &Stats, queue: &QueueRef, miss: &Miss) -> bool {
    let _g = queue.locked().await;
    let Some(state) = queue.release_if(miss.hash) else {
        return false;
    };
    queue_store::save(ctx, &state).await;
    let note = format!(
        "очередь кошелька снята автоматически: бандл {:#x} действовал до блока {} и не вошёл, nonce {} свободен",
        miss.hash, miss.last, miss.nonce
    );
    ctx.log(Level::Warn, "send.queue_released", note.clone(), None).await;
    stats.emit(MarketEvent::WalletQueue(WalletQueue {
        venue: ctx.venue(),
        account: ctx.account.clone().map(DexAccountId),
        state,
        nonce_taken: None,
        note: Some(note),
        overdue: false,
        stall: None,
        resolved: queue_stall::resolve(queue.stall(), queue_stall::End::Unknown(None)).map(Box::new),
    }));
    true
}

/// Позднее выяснение обмена, по которому квитанций нет (resolve_single.rs). Возвращает: None — ждать дальше.
/// Ошибки: TxNotIncluded с меткой «бандл истёк» — невход доказан; узел, StaleData, ключ — ядро спросит ещё.
pub async fn trade(p: &Parts, c: &SwapCtx, (hash, nonce): (B256, u64)) -> GatewayResult<Option<TradeResult>> {
    let ctx = &p.ctx;
    if !builders::here(ctx) {
        return Ok(None);
    }
    let from = match c.wallet {
        Some(w) => w,
        None => signer::address(ctx)?,
    };
    let Some(miss) = proven(ctx, &p.heads, from, (nonce, hash)).await? else {
        return Ok(None);
    };
    p.nonces.restore(ctx).await;
    let queue = p.nonces.queue_ref();
    let text = format!(
        "Закрытая транзакция {hash} не вошла: бандл действовал до блока {}, nonce {nonce} свободен — монет и расхода газа нет{}",
        miss.last,
        if free(ctx, &p.stats, &queue, &miss).await { "; очередь кошелька снята" } else { "" }
    );
    note(ctx, &p.heads, &p.stats, queue, miss).await;
    let t = Tracked::bare(TxOutcome::NotIncluded, None);
    let channels = c.chain.as_ref().map(|x| x.channels.clone()).unwrap_or_default();
    let chain = chain_tx::chain_tx(hash, nonce, channels, SendMethod::Bundle, &t, None);
    let e = Err(ctx.err(ErrorCode::TxNotIncluded, text).with_tx(chain).expired());
    let out = match &c.who {
        Some(w) => result::by(e, w),
        None => e,
    };
    swap_rebuild::tail(out, c.best_of.as_deref()).map(Some)
}
