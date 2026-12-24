//! Файл: venues/bsc_dex/send/track.rs
//! Что делает: итог транзакции — только через свой узел (решение 42), независимо от канала, и до тех пор, пока её
//! nonce не занят в блоке. На каждый новый блок (опрос блоков, решение 57) — eth_getTransactionReceipt по исходной транзакции и её
//! отменам. Квитанция исходной — «в блоке» (status 0x1) или «откат» (0x0); квитанция отмены — «не попала».
//! Нет квитанции дольше send.max_wait_blocks: nonce («latest») не занят — отмена (send/cancel.rs), дороже каждый раз;
//! занят — ещё send.replaced_confirm_blocks блоков ищем свою квитанцию и eth_getTransactionByHash (узел мог ещё не
//! проиндексировать, балансировщик RPC), только потом «вытеснена». Сбой узла, нет блоков — не ошибка: повтор.
//! Исход не установлен: лимит отмен (send.cancel_max_attempts), потолок цены газа отмены (send.cancel_max_gas_gwei),
//! время ожидания (send.queue_max_wait_s) — итог «исход неизвестен» (exec/txs.rs останавливает очередь). Хеш каждой
//! отправленной отмены — в журнал отмен Watch.cancels (для «чем найти», exec/txs.rs).
//! Решение 496, только legacy-транзакция сети без окна «выброшена» (Watch::fast, BSC): отмены ведёт
//! send/track_step.rs — цена по лестнице к потолку send.exit_gas_cap_gwei, лимит числа отмен очередь НЕ
//! останавливает (та же подписанная отмена подаётся повторно), по наступлению срока первой отмены — событие ядру
//! «очередь занята сверх срока». Предел один — send.queue_max_wait_s от запуска слежения (первая проверка цикла, для
//! всех веток); по нему — существующая остановка очереди, а последняя подписанная отмена передаётся остановленной
//! очереди, которая продолжает её подавать. Остальные сети — прежние ветки без изменений.
//! Решение 437 (1): у сети dex.gas_mode = eip1559_l1 (SendCfg.drop_wait задан) отмен нет — итог по времени и nonce
//! (send/track_l1.rs).
//! Кто вызывает: exec/txs.rs (задача трекера держит место в очереди кошелька).
//! От чего зависит: node/rpc.rs, send/track_util.rs, send/receipt.rs, send/cancel.rs, send/tx.rs (SendCfg), ctx.rs.
//! Настройки: send.max_wait_blocks, send.replaced_confirm_blocks, send.cancel_*, send.queue_max_wait_s,
//! send.bundle_max_blocks, feed.stale_after_ms (SendCfg).
//!
//! Источники: квитанция — execution-apis 16caee27 src/eth/transaction.yaml#L127-L165; null, пока нет в блоке — узел BSC
//! internal/ethapi/api.go#L2211-L2229; eth_getTransactionCount «latest» — src/eth/state.yaml; схема трекера —
//! research/flow/bsc_send.md, раздел 5.

use std::time::Instant;

use alloy_primitives::U64;
use serde_json::json;

use crate::core::types::TxOutcome;
use crate::storage::journal::Level;

use super::super::node::rpc;
use super::cancel;
use super::receipt;
pub use super::receipt::Receipt;
use super::track_look::Look;
use super::track_step::Fast;
use super::track_util::{Quiet, heads_rx, landed, next_head};
pub use super::track_util::{Tracked, Watch};

/// Ждёт, пока nonce не занят в блоке или исход не признан неизвестным (см. шапку). Возвращает: итог.
/// Ошибок нет — сбои узла повторяются.
pub async fn resolve(mut w: Watch) -> Tracked {
    if let Some(wait) = w.cfg.drop_wait {
        return super::track_l1::resolve(w, wait).await;
    }
    let mut fast = Fast::new(&w);
    let t = run(&w, &mut fast).await;
    // Решение 496: исход не установлен — последняя подписанная отмена и каналы уходят остановленной очереди.
    if t.unresolved.is_some()
        && let Some(f) = fast
    {
        f.leave(&mut w);
    }
    t
}

/// Цикл слежения (см. шапку). Принимает: что отслеживается, состояние «быстрой платной отмены» (None — другая сеть).
/// Возвращает: итог. Ошибок нет.
async fn run(w: &Watch, fast: &mut Option<Fast>) -> Tracked {
    let ctx = &w.ctx;
    let started = Instant::now();
    let mut rx = heads_rx(&w.heads);
    let mut quiet = Quiet::new(ctx, w.hash);
    let mut ours = w.variants.as_ref().map_or_else(||vec![w.hash], |m|m.hashes());
    let (mut price, mut since, mut cancels) = (w.price, w.sent_block, 0u64);
    let mut taken_at: Option<u64> = None;
    loop {
        // Решение 497 (M1, Р17.2): пока жив вопрос «Продать?», предел ожидания не действует.
        if started.elapsed() > w.cfg.queue_max_wait && !fast.as_ref().is_some_and(|f| f.ask_alive()) {
            let why = format!(
                "итог не установлен за send.queue_max_wait_s; последний сбой: {}{}",
                quiet.reason(),
                fast.as_ref().map_or("", |f| f.note())
            );
            return Tracked::bare(TxOutcome::Pending, Some(why));
        }
        let Some(head) = next_head(&mut rx, &w.cfg, &mut quiet).await else {
            continue;
        };
        // Недобранная глубина денежного круга — «ждём», не сбой (send/track_look.rs).
        match super::track_look::look(ctx, &ours, &mut quiet).await {
            Look::Landed(i, r) => return landed(w, &ours, i, *r),
            Look::Absent => {}
            Look::Again => continue,
        }
        if let Some(at) = taken_at {
            // Nonce занят, своей квитанции нет: узел знает нашу транзакцию в блоке — ждём квитанцию дальше.
            match receipt::in_block(ctx, &ours).await {
                Ok(true) => continue,
                Ok(false) if head >= at + w.cfg.replaced_confirm => {
                    return Tracked::bare(TxOutcome::Replaced, None);
                }
                Ok(false) => continue,
                Err(e) => {
                    quiet
                        .warn(
                            "by_hash",
                            format!("eth_getTransactionByHash: {}", e.message),
                        )
                        .await;
                    continue;
                }
            }
        }
        // Решение 497 (M1): знак человека на вопрос «Продать?» — на ближайшей голове, отсчёт срока заново.
        if let Some(f) = fast.as_mut()
            && f.manual_sign(w, &mut ours, &mut quiet, head).await
        {
            since = head;
            continue;
        }
        if head <= since + w.cfg.max_wait {
            continue;
        }
        let count: U64 =
            match rpc::call(ctx, "eth_getTransactionCount", json!([w.from, "latest"])).await {
                Ok(c) => c,
                Err(e) => {
                    quiet
                        .warn(
                            "nonce",
                            format!("nonce кошелька не прочитан: {}", e.message),
                        )
                        .await;
                    continue;
                }
            };
        if count.to::<u64>() > w.nonce {
            taken_at = Some(head);
            continue;
        }
        since = head;
        // Решение 496: BSC — шаг «быстрой платной отмены» (send/track_step.rs); остальные сети — как было, ниже.
        if let Some(f) = fast.as_mut() {
            match f.step(w, &mut ours, &mut quiet, head).await {
                Some(why) => return Tracked::bare(TxOutcome::Pending, Some(why)),
                None => continue,
            }
        }
        if cancels >= w.cfg.cancel_max_attempts {
            let why = format!(
                "отмен уже {cancels} (send.cancel_max_attempts), nonce {} не занят",
                w.nonce
            );
            return Tracked::bare(TxOutcome::Pending, Some(why));
        }
        let next = match cancel::at(w, price, head).await {
            Ok(p) if p.cap() <= w.cfg.cancel_max_wei => p,
            Ok(p) => {
                let why =
                    format!("цена газа следующей отмены {p} wei выше send.cancel_max_gas_gwei");
                return Tracked::bare(TxOutcome::Pending, Some(why));
            }
            Err(e) if w.strict_replacement() => {
                quiet
                    .warn(
                        "cancel_price",
                        format!("не получена цена замены на блоке {head}: {}", e.message),
                    )
                    .await;
                continue;
            }
            Err(e) => return Tracked::bare(TxOutcome::Pending, Some(e.message)),
        };
        // Решение 634: цена и счёт отмен растут, только если запрос ушёл в канал.
        let sent = cancel::send(w, next, head).await;
        if sent.as_ref().map_or_else(|e| e.posted, |_| true) {
            (price, cancels) = (next, cancels + 1);
        }
        match sent {
            Ok(h) => {
                ours.push(h);
                // «Чем найти» (exec/txs.rs): отмена могла занять nonce — её хеш нужен позднему выяснению.
                match w.cancels.lock() {
                    Ok(mut v) => v.push(h),
                    Err(p) => p.into_inner().push(h),
                }
                quiet.ok("cancel").await;
                let msg = format!(
                    "{} не попала за send.max_wait_blocks — отмена {h} (nonce {}, {next} wei)",
                    w.hash, w.nonce
                );
                ctx.log(Level::Warn, "send.tx_not_included", msg, None)
                    .await;
            }
            Err(e) => {
                let msg = format!(
                    "отмена (nonce {}, {next} wei) не ушла: {}",
                    w.nonce, e.error.message
                );
                quiet.warn("cancel", msg).await;
            }
        }
    }
}
