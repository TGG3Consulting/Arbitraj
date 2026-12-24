//! Файл: venues/bsc_dex/wallet/queue_watch.rs
//! Что делает: решение 496 — остановка очереди кошелька, поставленная бронью (Hold::halt в exec/direct_claim.rs,
//! exec/early_root.rs, exec/solidly_direct.rs, exec/settlement_swap.rs, hashflow/dispatch.rs) и пережившая свою
//! операцию, объявляется ядру событием WalletQueue и получает самоснятие по квитанции (wallet/auto_release.rs).
//! Сама бронь события не шлёт — и не должна: штатная бронь живёт один обмен и снимается итогом трекера
//! (send/settle.rs), событие на каждую дало бы тревогу «очередь остановлена» на каждом обмене. Но если операция вышла
//! с ошибкой, а бронь осталась, следующие операции кошелька получают QueueHalted, а ядро об остановке не знает
//! (ожидание очереди в ядре слепо, ворота входа открыты).
//! Задача на кошелёк: ждёт смены состояния очереди (wallet/nonce.rs Nonces::changed); видит «остановлена», которую
//! ещё никто не объявлял, — берёт замок очереди (то есть ждёт, пока операция, поставившая бронь, и её трекер отпустят
//! очередь); если после этого состояние всё та же остановка и её не объявил итог трекера — событие ядру, журнал и
//! самоснятие. После каждой обработки состояние перечитывается (на счёт уведомлений задача не полагается).
//! Действует на всех сетях (общий код очереди); отправку не меняет.
//! Кто вызывает: resubscribe_wallets.rs (задача кошелька).
//! От чего зависит: parts.rs, closed/watch.rs (resume, решение 627), wallet/nonce.rs, wallet/auto_release.rs, wallet/signer.rs, send/stats.rs.
//! Настройки: нет.

use crate::core::types::{DexAccountId, WalletQueue, WalletQueueState};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::parts::Parts;
use super::auto_release;
use super::signer;

/// Что делает: цикл задачи кошелька (см. шапку). Принимает: состояние адаптера, привязанное к кошельку. Не кончается
/// сама — её прерывает пересборка задач кошельков. Ошибок нет.
pub async fn run(p: Parts) {
    // Решение 627: невошедшие закрытые покупки — проверка до окончательности блока идёт дальше и после запуска. Не Ethereum — ничего.
    super::super::closed::watch::resume(&p).await;
    let changed = p.nonces.changed();
    loop {
        // Сначала подписка на смену, потом чтение состояния — смена между ними не теряется.
        let wake = changed.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        if !pending(&p) {
            wake.await;
            continue;
        }
        let guard = p.nonces.queue_ref().locked().await;
        let st = p.nonces.state();
        if matches!(st, WalletQueueState::Halted { .. })
            && p.nonces.announced().as_ref() != Some(&st)
        {
            announce(&p, st).await;
        }
        drop(guard);
    }
}

/// Стоит ли остановка, о которой ядру ещё не сообщали. Ошибок нет.
fn pending(p: &Parts) -> bool {
    let st = p.nonces.state();
    matches!(st, WalletQueueState::Halted { .. }) && p.nonces.announced().as_ref() != Some(&st)
}

/// Остановка пережила свою операцию: журнал, событие ядру, самоснятие по квитанции (если известны nonce и хеш).
/// Ошибок нет.
async fn announce(p: &Parts, st: WalletQueueState) {
    p.nonces.announce(&st);
    if let WalletQueueState::Halted {
        reason,
        nonce,
        hash,
        ..
    } = &st
    {
        let text = format!(
            "Бронь очереди кошелька пережила свою операцию — очередь остановлена: {reason}"
        );
        p.ctx
            .log(Level::Error, "send.queue_halted", text, None)
            .await;
        if let (Some(n), Some(h)) = (nonce, hash) {
            auto_release::resume(
                auto_release::Watch {
                    ctx: p.ctx.clone(),
                    heads: p.heads.clone(),
                    stats: p.stats.clone(),
                    queue: p.nonces.queue_ref(),
                    from: signer::address(&p.ctx).ok(),
                    nonce: *n,
                    hash: *h,
                    cancels: None,
                    resend: None,
                },
                p.clone(),
            );
        }
    }
    p.stats.emit(MarketEvent::WalletQueue(WalletQueue {
        venue: p.ctx.venue(),
        account: p.ctx.account.clone().map(DexAccountId),
        state: st,
        nonce_taken: None,
        note: None,
        overdue: false,
        // Решение 497 (E1): открытое застревание кошелька (если было) — в событие остановки.
        stall: super::queue_stall::current(p.nonces.queue_ref().stall()).map(Box::new),
        resolved: None,
    }));
}
