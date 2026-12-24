//! Файл: venues/bsc_dex/resubscribe_wallets.rs
//! Что делает: задачи кошельков DEX при подписке на рынок (решение 132): у каждого кошелька — своя очередь транзакций
//! (после запуска — из SQLite; остановленная — сразу ядру событием WalletQueue с id счёта) и свои изменения баланса
//! событиями (wallet/events.rs, решение 76) — для зачисления переводов без опроса; решение 496 — задача
//! wallet/queue_watch.rs: остановка-бронь, пережившая свою операцию, объявляется ядру и получает самоснятие. Кошельки добавили, удалили или
//! изменили — задачи кошельков пересобираются, подписка на пулы не трогается.
//! Кто вызывает: resubscribe.rs (subscribe, watch).
//! От чего зависит: parts.rs, parts_wallet.rs, wallet/{nonce,events}.rs, settings/accounts/.
//! Решение 333 (ревью Б1): событие WalletQueue — gateway/core_out_must.rs: при полном канале ядра не теряется никогда.
//! Настройки: нет своих (события — venue.balance_events и др., wallet/events.rs).

use crate::core::types::{DexAccountId, WalletQueue, WalletQueueState};
use crate::gateway::core_out_must::MustOut;
use crate::gateway::events::MarketEvent;

use super::parts::Parts;
use super::pools::listen::Pools;
use super::resubscribe::Subs;

impl Subs {
    /// Перезапускает задачи кошельков. Принимает: состояние адаптера, окружение слушателей (новая подписка) или None —
    /// прежнее (изменились кошельки). Ошибок нет: подписки ещё не было — ничего не делает.
    pub async fn wallets(&self, p: &Parts, pools: Option<Pools>) {
        let pools = {
            let mut cur = self.pools.lock().unwrap_or_else(|x| x.into_inner());
            if let Some(x) = pools {
                *cur = Some(x);
            }
            cur.clone()
        };
        let Some(pools) = pools else { return };
        let mut new = Vec::new();
        for w in p.ctx.settings.accounts().wallets() {
            let b = p.bound(&w.id);
            b.nonces.restore(&b.ctx).await;
            if let st @ WalletQueueState::Halted { .. } = b.nonces.state() {
                let q = WalletQueue {
                    venue: b.ctx.venue(),
                    account: Some(DexAccountId(w.id.clone())),
                    state: st.clone(),
                    nonce_taken: None,
                    note: None,
                    overdue: false,
                    stall: None,
                    resolved: None,
                };
                // Решение 333 (ревью Б1): «остановлена» не теряется при полном канале ядра — ждёт места в очереди
                // денежных событий (впереди уведомлений), без настройки.
                MustOut::new(pools.out.clone(), &p.ctx.settings, &p.ctx.journal)
                    .send(MarketEvent::WalletQueue(q));
                // Решение 496: это состояние ядру объявлено — wallet/queue_watch.rs не объявит его второй раз.
                b.nonces.announce(&st);
                // Решение 408 (ответ Тиграна 9б): остановленная до перезапуска — тоже проверка по блокам (одна задача
                // на транзакцию, wallet/auto_release.rs); nonce и хеш неизвестны — только человек.
                // Ключ закрыт (секреты не разблокированы) — адрес возьмёт сама задача после разблокировки (ревью t193 М5).
                if let WalletQueueState::Halted {
                    nonce: Some(n),
                    hash: Some(h),
                    ..
                } = &st
                {
                    // Решение 497 (Q2): подписанная отмена этого nonce, записанная до подачи, — подаётся дальше и после
                    // перезапуска (каналы — текущие готовые; только legacy-транзакция — BSC).
                    let row = super::wallet::queue_store::cancels_load(&b.ctx).await.ok().flatten();
                    let resend = row.as_ref().and_then(|r| resend_of(&b, r, *n));
                    super::wallet::auto_release::resume(
                        super::wallet::auto_release::Watch {
                            ctx: b.ctx.clone(),
                            heads: b.heads.clone(),
                            stats: b.stats.clone(),
                            queue: b.nonces.queue_ref(),
                            from: super::wallet::signer::address(&b.ctx).ok(),
                            nonce: *n,
                            hash: *h,
                            cancels: None,
                            resend,
                        },
                        b.clone(),
                    );
                }
            }
            // Решение 627: невошедшие закрытые покупки — проверка до окончательности блока продолжается после запуска.
            super::closed::watch::resume(&b).await;
            // Решение 496: бронь очереди, пережившая свою операцию, — событием ядру и самоснятие (wallet/queue_watch.rs).
            new.push(tokio::spawn(super::wallet::queue_watch::run(b.clone())));
            let mut pw = pools.clone();
            pw.ctx = b.ctx.clone();
            new.push(tokio::spawn(super::wallet::events::run(
                pw,
                b.inflows.clone(),
            )));
        }
        let mut tasks = self.wallet_tasks.lock().unwrap_or_else(|x| x.into_inner());
        for old in tasks.drain(..) {
            old.abort();
        }
        *tasks = new;
    }
}

/// Решение 497 (Q2): повторная подача последней подписанной отмены остановленной очереди после перезапуска. Принимает:
/// окружение кошелька, строку попыток, nonce остановленной транзакции. Возвращает: Resend — строка этого nonce с RLP
/// legacy-транзакции (первый байт ≥ 0xc0 — BSC; тип 2 Base/Ethereum не подаётся, как до релиза), каналы — текущие
/// готовые, send.bundle_max_blocks и send.max_wait_blocks прочитаны сейчас (исходной в полёте нет — решение 398 о
/// каналах «до отправки» тут неприменимо). Не задано или каналов нет — None (очередь ждёт человека, как раньше).
/// Ошибок нет.
fn resend_of(
    b: &Parts,
    row: &super::wallet::queue_store::Cancels,
    nonce: u64,
) -> Option<super::send::track_util::Resend> {
    let raw = row.raw.clone().filter(|r| row.nonce == nonce && r.first().is_some_and(|x| *x >= 0xc0))?;
    let hash = alloy_primitives::keccak256(&raw);
    // Решение 497 (R2): записанная попытка — замещение (сделка) — только частные каналы; пустая отмена — и public.
    let purpose = if row.subs.contains(&hash) {
        super::send::Purpose::Deal
    } else {
        super::send::Purpose::EmptyCancel
    };
    let ready = super::send::select_for(&b.ctx, &b.stats, purpose).ok()?;
    Some(super::send::track_util::Resend {
        hash,
        raw,
        ready,
        bundle_max: b.ctx.int("send.bundle_max_blocks").ok()?,
        every: b.ctx.int("send.max_wait_blocks").ok()?,
    })
}
