//! Файл: venues/bsc_dex/exec/settlement_unsent.rs.
//! Что делает: шаг с журналом settlement_intent (поручения RFQ hashflow / hanji; решение 539: денежного круга больше
//! нет, механизм остался у RFQ) — подпись зарезервирована до отправки (settlement_swap::reserve,
//! hashflow::reserve: очередь кошелька «остановлена» и записана в SQLite), а все каналы ответили отказом
//! (ChannelRejected: send/absent.rs подтвердил своим узлом — транзакции нет ни в блоке, ни в пуле). Транзакция точно
//! не ушла: остановка именно этой подписи снимается (очередь свободна, запись SQLite обновлена, журнал), подготовленная
//! запись шага settlement_intent с этим хешем закрывается в архив попыток — как «закрыта до сетевой отправки» у RFQ
//! (hashflow/dispatch.rs) и слота Fermi (fermi/execute_submit.rs); эталон обычной сделки — exec/solidly_direct.rs
//! dispatch (отказ канала — очередь свободна).
//! Кто вызывает: exec/txs.rs (send_with_gas) — после отказа send::dispatch в денежном шаге.
//! От чего зависит: wallet/nonce.rs (Slot, Hold), wallet/queue_ref.rs (release_if), wallet/queue_store.rs,
//! gateway/settlement_intent.rs (current_key, load, archive_attempt), ctx.rs (журнал).
//! Настройки: нет. Тесты — exec/settlement_unsent_tests.rs.

use alloy_primitives::B256;

use crate::gateway::settlement_intent as intent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::wallet::{queue_ref::QueueRef, queue_store};

/// Что делает: снимает резерв подписи, которая точно не ушла (все каналы отказали, узел её не знает).
/// Принимает: контекст, ссылку на очередь (slot.hold().queue_ref(); замок очереди ещё у вызывающего), хеш подписи,
/// причину отказа каналов.
/// Возвращает: ничего. Очередь освобождается, только если она остановлена именно этой подписью (иначе не трогается);
/// запись шага закрывается, только если в ней этот же хеш.
/// Ошибки: нет — сбой базы при закрытии записи шага уходит в журнал (запись остаётся, следующий повтор шага получит
/// «исход неизвестен» и сверку по хешу, как раньше).
pub async fn release(ctx: &Ctx, queue: &QueueRef, hash: B256, why: &str) {
    if let Some(free) = queue.release_if(hash) {
        queue_store::save(ctx, &free).await;
        let msg = format!(
            "Очередь кошелька снова свободна: транзакция {hash} денежного шага не ушла — все каналы отказали ({why})"
        );
        ctx.log(Level::Warn, "send.queue_released_unsent", msg, None)
            .await;
    }
    let Some(key) = intent::current_key() else {
        return;
    };
    let db = ctx.journal.db();
    let closed = match intent::load(db, &key).await {
        Ok(Some(entry)) if entry.lookup.venue_ref.as_deref() == Some(hash.to_string().as_str()) => {
            intent::archive_attempt(db, &key, &entry, "Все каналы отказали до приёма транзакции")
                .await
        }
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = closed {
        let msg =
            format!("Запись денежного шага {key} не закрыта после отказа каналов по {hash}: {e}");
        ctx.log(Level::Error, "send.queue_released_unsent", msg, None)
            .await;
    }
}
