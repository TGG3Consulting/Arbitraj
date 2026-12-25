//! Файл: venues/bsc_dex/closed/reserve.rs
//! Что делает: решение 670 — бронь подписанной котировки (Hashflow, 0x, AirSwap, Native, Tokenlon и др.) у закрытой отправки: то же, что
//! exec/txs.rs делает перед открытой, — срок и предел газа котировки, запись шага settlement_intent с хешем и nonce до первого запроса,
//! остановка очереди этой подписью. Бандл не вошёл — запись закрывается в архив попыток: войти он уже не может (closed/track.rs), а с
//! открытой записью следующая попытка той же сделки ждала бы исхода, которого не будет.
//! Обмен своим сборщиком и прямым модулем брони не ведёт: его данные — в строке попыток (exec/restart_row.rs, wallet/closed_row.rs).
//! Кто вызывает: closed/send.rs. От чего зависит: hashflow/dispatch.rs, gateway/settlement_intent.rs, exec/swap_ctx.rs, ctx.rs.
//! Настройки: пределы газа источников (через hashflow/dispatch.rs).

use alloy_primitives::{B256, U256};

use crate::gateway::errors::GatewayResult;
use crate::gateway::settlement_intent as intent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::swap_ctx;
use super::super::hashflow;
use super::super::wallet::nonce::Slot;

/// Бронь до отправки. Принимает: окружение, место в очереди, (nonce, хеш), (весь запас газа и суммы, только газ). Возвращает: бронь
/// взята; нет — отправляют не подписанную котировку. Ошибки: котировка истекла или дороже предела, шаг уже отправлен
/// (OutcomeUnknown), база — ничего не ушло.
pub async fn take(ctx: &Ctx, slot: &Slot, (nonce, hash): (u64, B256), (need, fee_only): (U256, U256)) -> GatewayResult<bool> {
    let Some(mark) = hashflow::marker_as(ctx, hash, nonce, None, need, fee_only)? else {
        return Ok(false);
    };
    // Отмен у бандла нет: список известен и пуст — исход после перезапуска выясняет closed/late.rs.
    let mark = swap_ctx::with_cancels(mark, &[]);
    intent::before_send(&mark).await?;
    hashflow::reserve(ctx, slot, &mark).await?;
    Ok(true)
}

/// Подпись точно не вошла: запись шага — в архив попыток. Ошибок нет: не закрылась — журнал, следующая попытка выяснит исход по хешу.
pub async fn close(ctx: &Ctx, hash: B256, why: &str) {
    let Some(key) = intent::current_key() else {
        return;
    };
    let db = ctx.journal.db();
    let closed = match intent::load(db, &key).await {
        Ok(Some(e)) if e.lookup.venue_ref.as_deref() == Some(hash.to_string().as_str()) => intent::archive_attempt(db, &key, &e, why).await,
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = closed {
        ctx.log(Level::Error, "send.queue_released_unsent", format!("Запись шага {key} по {hash} не закрыта: {e}"), None).await;
    }
}
