//! Файл: venues/bsc_dex/wallet/auto_release.rs
//! Что делает: решение 408, ответ Тиграна 18.11 на вопрос 9б — очередь кошелька, остановленная до ручной проверки
//! (исход удержанной транзакции не установлен, send/settle.rs halt), снимается САМА, если транзакция всё же вошла в блок:
//! на каждом новом блоке (голова node/heads.rs — та, что уже опрашивается, решение 57), ТОЛЬКО пока очередь стоит
//! с этой транзакцией:
//! 1. nonce удержанной транзакции занят в блоке — eth_getTransactionCount(кошелёк, "latest") > nonce;
//! 2. квитанция по её хешу — eth_getTransactionReceipt: есть, transactionHash — наш хеш, from — наш кошелёк, блок
//!    известен.
//!
//! Оба условия — очередь свободна (запомненный nonce забыт — берётся у узла, как при ручном снятии), SQLite, журнал
//! send.queue_released и событие ядру WalletQueue с пометкой «снята автоматически: транзакция 0x… вошла в блок N»
//! (Telegram send.queue_released — core/queue_notify.rs); снятие и запись — под замком очереди с повторной проверкой
//! «стоит эта транзакция» (ревью t193 М6). Квитанция есть, но не наша (hash / from) — проверка прекращается, снимает
//! человек; nonce занят, а квитанции нет — проверка идёт дальше, пока очередь стоит (ревью t193 М4, журнал один раз).
//! Очередь сняли, остановка другая или кошелёк удалён — задача кончается без запросов; ключ закрыт (секреты не
//! разблокированы) — ждёт без запросов к узлу, после разблокировки проверяет (ревью t193 М5). Ошибка узла — следующий
//! блок.
//! Решение 496: «наша квитанция» — по ЛЮБОМУ нашему хешу этого nonce: исходная транзакция и её отмены (строка SQLite,
//! записанная до отправки отмены, и журнал отмен трекера в памяти — wallet/auto_release_hashes.rs); вошла отмена —
//! пометка «отмена 0x… транзакции 0x… вошла в блок N». Nonce заняла транзакция, не совпавшая с намерением
//! (preintent_recover Foreign), и это наша отмена — очередь снимается так же. Действует на всех сетях.
//! Решение 496 (BSC, до перезапуска): пока nonce не занят, задача раз в send.max_wait_blocks подаёт последнюю
//! подписанную отмену трекера во все каналы исходной транзакции (Watch.resend) — без предела по времени, пока очередь
//! стоит с этой транзакцией; человек снял очередь — на следующем блоке задача кончается.
//! Одна задача на транзакцию (по хешу): остановка в трекере и восстановление после запуска не запускают две.
//! Решение 497 (Q3): подписанной отмены нет из-за нехватки газа (память застревания: wallet/queue_stall.rs feed) —
//! раз в send.max_wait_blocks попытка подписать её после пополнения (send/gas_feed.rs); удалась — событие без
//! gas_short и обычная подача.
//! Кто вызывает: send/settle.rs (halt), resubscribe_wallets.rs (остановленная очередь после запуска).
//! От чего зависит: wallet/queue_ref.rs (QueueRef), wallet/queue_store.rs, wallet/signer.rs, node/heads.rs, node/rpc.rs,
//! send/stats.rs, ctx.rs, settings/accounts (кошелёк есть).
//! Настройки: нет (ритм — голова сети, bsc.blocks_poll_ms).
//!
//! eth_getTransactionCount — execution-apis 16caee27 src/eth/state.yaml; eth_getTransactionReceipt (transactionHash,
//! from, blockNumber; null — транзакции нет в блоке) — execution-apis 16caee27 src/eth/transaction.yaml, схема
//! src/schemas/receipt.yaml:
//! https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/transaction.yaml

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::{Address, B256, U64};
use serde_json::json;

use crate::core::types::{DexAccountId, WalletQueue, WalletQueueState};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::heads::Heads;
use super::super::node::rpc;
use super::super::send::stats::Stats;
use super::super::send::track_util::{CancelLog, Resend};
use super::auto_release_hashes::{self as hashes, Decision, Mined};
use super::queue_ref::QueueRef;
use super::queue_store;
use super::signer;

/// Хеши транзакций, по которым уже идёт задача.
static RUNNING: LazyLock<Mutex<HashSet<B256>>> = LazyLock::new(Default::default);

/// Что проверять: окружение кошелька и удержанная транзакция.
pub struct Watch {
    pub ctx: Ctx,
    pub heads: Heads,
    pub stats: Stats,
    pub queue: QueueRef,
    /// Адрес кошелька; None — ключ ещё не открыт (секреты закрыты): адрес берётся на каждом блоке, пока не откроются
    /// (ревью t193 М5), без запросов к узлу.
    pub from: Option<Address>,
    pub nonce: u64,
    pub hash: B256,
    /// Решение 496: журнал отмен трекера в памяти (send/track_util.rs CancelLog); None — после перезапуска (отмены
    /// тогда только из строки SQLite).
    pub cancels: Option<CancelLog>,
    /// Решение 496: последняя подписанная отмена и каналы исходной транзакции (от трекера, send/settle.rs) — пока
    /// nonce не занят, она подаётся повторно раз в send.max_wait_blocks. None — подавать нечего (другая сеть, отмен не
    /// было, перезапуск: подписанная отмена и каналы в SQLite не хранятся — только слежение).
    pub resend: Option<Resend>,
}

/// Что делает: запустить проверку на каждом блоке (если по этому хешу её ещё нет). Ошибок нет.
pub fn spawn(w: Watch) {
    start(w, None);
}

pub(in crate::venues::bsc_dex) fn resume(w: Watch, p: super::super::parts::Parts) {
    start(w, Some(p));
}

fn start(w: Watch, p: Option<super::super::parts::Parts>) {
    if !RUNNING
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(w.hash)
    {
        return;
    }
    // Решение 497 (REGRESSION-batch.md §4б): автоснятие читает узел (квитанции, nonce) классом сделки Trade — как
    // трекер (exec/txs.rs: priority::scope), а не фоном наравне с пачками котировок. Задача tokio класс не наследует.
    tokio::spawn(crate::gateway::urgency::scope(
        crate::gateway::urgency::Urgency::Trade,
        async move {
            let hash = w.hash;
            run(w, p).await;
            RUNNING
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&hash);
        },
    ));
}

/// Остановка всё та же (Halted с этим хешем). Ошибок нет.
fn same(w: &Watch) -> bool {
    matches!(w.queue.state(), WalletQueueState::Halted { hash: Some(h), .. } if h == w.hash)
}

/// Цикл по блокам (см. шапку). Ошибок нет.
async fn run(mut w: Watch, p: Option<super::super::parts::Parts>) {
    let mut rx = w.heads.watch();
    let mut said = false;
    let mut ordinary = false;
    let mut scan_after = None;
    // Решение 496 (К4): блок прошлой подачи отмены; начальное значение — блок остановки (первая голова задачи).
    let mut fed: Option<u64> = None;
    let mut fed_said = false;
    while rx.changed().await.is_ok() {
        if !same(&w) {
            return;
        }
        // Ревью t193 (М5): кошелёк удалён — задача кончается; ключ закрыт — ждём разблокировки секретов.
        let gone = w
            .ctx
            .account
            .as_deref()
            .is_some_and(|id| w.ctx.settings.accounts().wallet(id).is_none());
        if gone {
            return;
        }
        let Some(from) = w.from.or_else(|| signer::address(&w.ctx).ok()) else {
            continue;
        };
        if scan_after.is_some_and(|at| std::time::Instant::now() < at) {
            continue;
        }
        let Ok(n) =
            rpc::call::<U64>(&w.ctx, "eth_getTransactionCount", json!([from, "latest"])).await
        else {
            continue;
        };
        if n.to::<u64>() <= w.nonce {
            // Решение 496: nonce не занят — раз в срок та же подписанная отмена подаётся во все каналы исходной
            // транзакции (ничего не подписывается, монета газа не проверяется). Отметка блока ставится ДО подачи при
            // любом ответе каналов (К4); очередь уже сняли — подачи нет (проверка в начале витка и здесь).
            let head = rx.borrow_and_update().as_ref().map(|h| h.number);
            if let (Some(r), Some(head)) = (&w.resend, head) {
                let last = *fed.get_or_insert(head);
                if head >= last + r.every && same(&w) {
                    if fed == Some(last) && !fed_said {
                        fed_said = true;
                        let t = format!(
                            "Очередь кошелька: nonce {} не занят — отмена {:#x} подаётся дальше раз в {} блоков, пока \
                             очередь стоит",
                            w.nonce, r.hash, r.every
                        );
                        w.ctx.log(Level::Warn, "send.queue_halted", t, None).await;
                    }
                    fed = Some(head);
                    super::super::send::resubmit(&w.ctx, &r.ready, &r.raw, head + r.bundle_max)
                        .await;
                }
            } else if let (None, Some(f), Some(head)) =
                (&w.resend, super::queue_stall::feed(w.queue.stall()), head)
            {
                // Решение 497 (Q3): подписанной отмены нет из-за нехватки газа — раз в send.max_wait_blocks попытка
                // подписать её (send/gas_feed.rs); удалась — событие (gas_short снят: ядро gas.funded), дальше обычная
                // подача.
                let last = *fed.get_or_insert(head);
                if head >= last + f.every && same(&w) {
                    fed = Some(head);
                    if let Some(r) = (f.run)(head).await {
                        w.resend = Some(r);
                        emit_stall(&w);
                    } else if super::queue_stall::take_changed(w.queue.stall()) {
                        // Доделка шага 9: нехватка изменилась (пришло меньше нужного) — событие с новыми цифрами.
                        emit_stall(&w);
                    }
                }
            }
            continue;
        }
        if !ordinary {
            match super::super::send::tip_variants::load(&w.ctx, w.hash).await {
                Ok(Some(m)) => {
                    // A bare-hash receipt alone cannot validate the winning variant or its monetary outcome.
                    let Some(parts) = p.as_ref() else {
                        // Аудит 3C C8: без Parts (вызов после перезапуска) — не молча: запись журнала.
                        let text = format!(
                            "{} (nonce {}): варианты чаевых — автоснятие после перезапуска невозможно, очередь ждёт ручной сверки",
                            w.hash, w.nonce
                        );
                        w.ctx
                            .log(
                                crate::storage::journal::Level::Warn,
                                "wallet.auto_release_manual",
                                text,
                                None,
                            )
                            .await;
                        return;
                    };
                    if !super::atomic_release::recover(parts, &m, from, w.nonce).await && !said {
                        w.ctx.log(Level::Warn,"send.queue_halted",format!("Варианты свопа {}: ожидается подтверждённая квитанция и факт расчёта",w.hash),None).await;
                        said = true;
                    }
                    continue;
                }
                Ok(None) => {
                    use super::preintent_recover::{self, Recovery};
                    match preintent_recover::recover(&w.ctx, &w.queue, from, w.nonce, w.hash).await
                    {
                        Ok(Recovery::Ordinary) => ordinary = true,
                        Ok(Recovery::Adopted(m)) => {
                            w.hash = m.root;
                            if let Some(parts) = p.as_ref() {
                                super::atomic_release::recover(parts, &m, from, w.nonce).await;
                            }
                            continue;
                        }
                        Ok(Recovery::Foreign(hash)) => {
                            // Решение 496: nonce могла занять наша же отмена — тогда очередь снимается.
                            let held = (w.nonce, w.hash);
                            if let Some(block) =
                                hashes::cancel_block(&w.ctx, from, held, w.cancels.as_ref(), hash)
                                    .await
                            {
                                return release(&w, hash, block).await;
                            }
                            w.ctx.log(Level::Warn, "send.queue_halted",
                                format!("Nonce {} подтверждён другой транзакцией {hash:#x}; исходный вызов свопа не совпал, очередь ждёт ручной сверки", w.nonce), None).await;
                            return;
                        }
                        Ok(Recovery::Waiting) | Err(_) => {
                            // Historical nonce reads are significantly heavier than watching the latest count.
                            scan_after = Some(
                                std::time::Instant::now() + std::time::Duration::from_secs(10),
                            );
                            continue;
                        }
                    }
                }
                Err(_) => continue,
            }
        }
        // Решение 496: квитанции всех наших хешей nonce — исходной и её отмен.
        let mut found = Vec::new();
        let mut failed = false;
        for h in hashes::hashes(&w.ctx, w.nonce, w.hash, w.cancels.as_ref()).await {
            match rpc::call::<Option<Mined>>(&w.ctx, "eth_getTransactionReceipt", json!([h])).await
            {
                Ok(Some(m)) => found.push((h, m)),
                Ok(None) => {}
                Err(_) => failed = true,
            }
        }
        match hashes::decide(from, &found) {
            Decision::Ours(h, block) => return release(&w, h, block).await,
            // Ревью t193 (М4): квитанция чужая — окончательно: снимает человек.
            Decision::Foreign(i) => {
                let (h, m) = &found[i];
                let t = format!(
                    "Очередь кошелька: квитанция по хешу {:#x} не наша (transactionHash {:#x}, from {:#x}) — очередь \
                     стоит, снимает человек",
                    h, m.transaction_hash, m.from
                );
                return w.ctx.log(Level::Warn, "send.queue_halted", t, None).await;
            }
            // Узел не ответил по части хешей — следующий блок.
            Decision::Absent if failed => continue,
            // Ревью t193 (М4): квитанции нет при занятом nonce — проверка идёт дальше, пока очередь стоит с этой
            // транзакцией (журнал — один раз).
            Decision::Absent => {
                if !said {
                    said = true;
                    let t = format!(
                        "Очередь кошелька: nonce {} занят, квитанции транзакции {:#x} пока нет — проверка на каждом \
                         блоке, пока очередь стоит; снять может и человек",
                        w.nonce, w.hash
                    );
                    w.ctx.log(Level::Warn, "send.queue_halted", t, None).await;
                }
            }
        }
    }
}

/// Решение 497 (Q3): событие остановленной очереди с текущим застреванием (нехватка газа снята). Ошибок нет.
fn emit_stall(w: &Watch) {
    w.stats.emit(MarketEvent::WalletQueue(WalletQueue {
        venue: w.ctx.venue(),
        account: w.ctx.account.clone().map(DexAccountId),
        state: w.queue.state(),
        nonce_taken: None,
        note: None,
        overdue: false,
        stall: super::queue_stall::current(w.queue.stall()).map(Box::new),
        resolved: None,
    }));
}

/// Снять очередь: под замком очереди (ревью t193 М6) — снова проверка «стоит эта транзакция», свободна, SQLite,
/// журнал, событие ядру с пометкой. Принимает: что проверяли, хеш вошедшей транзакции (исходная или её отмена —
/// решение 496), блок. Ошибок нет.
async fn release(w: &Watch, hit: B256, block: u64) {
    let note = if hit == w.hash {
        format!(
            "очередь кошелька снята автоматически: транзакция {:#x} вошла в блок {block}",
            w.hash
        )
    } else {
        format!(
            "очередь кошелька снята автоматически: отмена {hit:#x} транзакции {:#x} вошла в блок {block}",
            w.hash
        )
    };
    let _g = w.queue.locked().await;
    let Some(state) = w.queue.release_if(w.hash) else {
        return;
    };
    queue_store::save(&w.ctx, &state).await;
    w.ctx
        .log(Level::Warn, "send.queue_released", note.clone(), None)
        .await;
    w.stats.emit(MarketEvent::WalletQueue(WalletQueue {
        venue: w.ctx.venue(),
        account: w.ctx.account.clone().map(DexAccountId),
        state,
        nonce_taken: None,
        note: Some(note),
        overdue: false,
        stall: None,
        // Решение 497 (E1): вошедшая (исходная, замещение или отмена) закрывает застревание.
        resolved: super::queue_stall::resolve(
            w.queue.stall(),
            super::queue_stall::End::Landed(hit, block),
        )
        .map(Box::new),
    }));
}
