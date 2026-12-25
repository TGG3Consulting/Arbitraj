//! Файл: venues/bsc_dex/closed/track.rs
//! Что делает: решение 627 — слежение за транзакцией, которая ушла только бандлами на точные блоки. Отмен нет: после
//! последнего целевого блока такой бандл в цепь войти не может. На каждой голове — квитанция своим узлом. «Не вошла» и nonce
//! свободен — только когда верно всё: голова выше последнего целевого блока, квитанции нет, nonce, прочитанный НА этой голове
//! (а не «latest» — отставший узел дал бы ложное «свободен»), не занят. Узел не ответил — ждём следующую голову; исхода нет
//! за send.queue_max_wait_s — «исход неизвестен», очередь останавливается, как у любой транзакции. Nonce занят, а квитанции
//! нет — сначала квитанции прежних наших хешей этого nonce (нашлась — «не вошла», место занято ею), потом ещё
//! send.replaced_confirm_blocks блоков ищем свою, потом «вытеснена». Таймаут строителя не мешает: бандл привязан к блоку.
//! Решение 670: у продажи (fast) невход виден уже на голове последнего целевого блока: nonce, прочитанный на нём, свободен — значит, в
//! этом блоке транзакции нет, а в другой она войти не может. Так следующая попытка успевает в следующий блок.
//! Кто вызывает: closed/send.rs. От чего зависит: send/{track_util, track_look, receipt, tx}.rs, node/{call, rpc}.rs.
//! Настройки: нет своих чтений — всё в SendCfg до отправки (решение 398).

use std::time::Instant;

use alloy_primitives::{Address, B256, U64};
use serde_json::json;

use crate::core::types::TxOutcome;
use crate::storage::journal::Level;

use super::super::exec::txs::Env;
use super::super::node::{call::block_tag, rpc};
use super::super::send::receipt::{self, Receipt};
use super::super::send::track_look::{self, Look};
use super::super::send::track_util::{Quiet, Tracked, heads_rx, next_head};
use super::super::send::tx::SendCfg;
use super::super::wallet::closed_row;

/// Что отслеживать.
pub struct Watch {
    pub env: Env,
    pub cfg: SendCfg,
    pub hash: B256,
    pub nonce: u64,
    pub from: Address,
    /// Первый и последний целевой блок бандла.
    pub blocks: (u64, u64),
    /// Строители, которые приняли бандл или не ответили ясно.
    pub channels: Vec<String>,
    /// Решать на последнем целевом блоке, а не после него (продажа).
    pub fast: bool,
}

/// Ждёт итога (см. шапку). Ошибок нет — сбои узла повторяются.
pub async fn resolve(w: &Watch) -> Tracked {
    let ctx = &w.env.ctx;
    let started = Instant::now();
    let mut rx = heads_rx(&w.env.heads);
    let mut quiet = Quiet::new(ctx, w.hash);
    let ours = [w.hash];
    let mut taken_at: Option<u64> = None;
    // Целевой блок мог появиться, пока отвечали строители, — его голову ждать второй раз не надо.
    let mut seen = w.env.heads.latest().map(|h| h.number).filter(|n| *n >= w.blocks.0);
    loop {
        if started.elapsed() > w.cfg.queue_max_wait {
            let why = format!("итог не установлен за send.queue_max_wait_s; последний сбой: {}", quiet.reason());
            return Tracked::bare(TxOutcome::Pending, Some(why));
        }
        let head = match seen.take() {
            Some(n) => n,
            None => match next_head(&mut rx, &w.cfg, &mut quiet).await {
                Some(n) => n,
                None => continue,
            },
        };
        match track_look::look(ctx, &ours, &mut quiet).await {
            Look::Landed(_, r) => return landed(w, *r),
            Look::Absent => {}
            Look::Again => continue,
        }
        if head < w.blocks.1 || (head == w.blocks.1 && !w.fast) {
            continue;
        }
        if let Some(at) = taken_at {
            // Nonce могла занять наша же прежняя транзакция — невошедшая закрытая после перестройки цепи.
            for h in closed_row::others(ctx, w.nonce, w.hash).await {
                if let Ok(Some(r)) = receipt::read(ctx, h).await {
                    return Tracked { outcome: TxOutcome::NotIncluded, receipt: None, cancel: Some((h, r)), unresolved: None };
                }
            }
            match receipt::in_block(ctx, &ours).await {
                Ok(false) if head >= at + w.cfg.replaced_confirm => return Tracked::bare(TxOutcome::Replaced, None),
                Ok(_) => {}
                Err(e) => quiet.warn("by_hash", format!("eth_getTransactionByHash: {}", e.message)).await,
            }
            continue;
        }
        match rpc::call::<U64>(ctx, "eth_getTransactionCount", json!([w.from, block_tag(head)])).await {
            Ok(n) if n.to::<u64>() > w.nonce => taken_at = Some(head),
            Ok(_) => return missed(w, head).await,
            Err(e) => quiet.warn("nonce", format!("nonce кошелька на блоке {head} не прочитан: {}", e.message)).await,
        }
    }
}

/// Итог по квитанции. Какой строитель собрал блок, засчитывается всем принявшим (spec-K К-6). Ошибок нет.
fn landed(w: &Watch, r: Receipt) -> Tracked {
    let ok = r.status == U64::from(1u8);
    for id in &w.channels {
        w.env.stats.update(id, |s| s.included_shared += 1);
    }
    let outcome = if ok { TxOutcome::Included } else { TxOutcome::Reverted };
    Tracked { outcome, receipt: Some(r), cancel: None, unresolved: None }
}

/// Не вошла: запись журнала и итог без отмены. Ошибок нет.
async fn missed(w: &Watch, head: u64) -> Tracked {
    let text = format!(
        "{} не вошла: бандл действовал до блока {}, на блоке {head} квитанции нет и nonce {} свободен — газ не потрачен, отмены нет",
        w.hash, w.blocks.1, w.nonce
    );
    w.env.ctx.log(Level::Warn, "send.tx_not_included", text, None).await;
    Tracked::bare(TxOutcome::NotIncluded, None)
}
