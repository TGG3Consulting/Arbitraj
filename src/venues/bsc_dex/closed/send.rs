//! Файл: venues/bsc_dex/closed/send.rs
//! Что делает: решение 627 — одна транзакция закрытым путём от начала до итога. Шаги те же и в том же порядке, что у
//! exec/txs.rs send_with_gas: настройки отправки, сверка сети, цена газа и предел пары, nonce, лимит газа, подписант, подпись,
//! запас нативной монеты, резерв цикла, строка попыток, отправка, слежение отдельной задачей с удержанием очереди. Отличия:
//! вместо каналов — строители (closed/bundle.rs), целевые блоки — от головы, прочитанной после подписи; отмена не
//! подписывается и не шлётся никогда; слежение — closed/track.rs. Чаевые — нижние (по режиму send.tip_mode).
//! Кто вызывает: closed/path.rs submit.
//! От чего зависит: closed/{bundle, track, guard}.rs, exec/{txs, tx_fee, gas_fund, restart_row, chain_tx, swap_ctx}.rs,
//! send/{tx, settle, sent_log}.rs, wallet/{nonce, signer}.rs, node/chain_seen.rs, gateway/{cycle_guard, urgency}.rs.
//! Настройки: send.* через send/tx.rs (SendCfg — до отправки); send.bundle_max_blocks — сколько блоков подряд.

use alloy_primitives::{Address, Bytes, TxKind, U256};

use crate::core::types::{SendMethod, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::{cycle_guard, urgency};

use super::super::exec::txs::{Done, Env, before_post};
use super::super::exec::{chain_tx, gas_fund, restart_row, swap_ctx, tx_fee};
use super::super::node::chain_seen;
use super::super::send::settle::{self, After};
use super::super::send::track::Tracked;
use super::super::send::track_util::Follow;
use super::super::send::{sent_log, tx};
use super::super::wallet::{inflows::SwapGuard, nonce::Slot, queue_store, signer};
use super::path::Closed;
use super::{bundle, guard, track};

/// Отправляет обмен строителям и ждёт итога. Принимает: окружение, место в очереди, путь, (адрес, данные, сумма), отметку
/// «идёт обмен» (держится до итога), предел цены газа пары. Возвращает: Done; «не вошла» — без отмены, nonce свободен (и
/// когда ясно отказали все строители).
/// Ошибки: до отправки — настройки, узел, откат оценки газа, NoRoute (цена газа выше предела пары), InsufficientBalance;
/// OutcomeUnknown — исход не установлен, очередь остановлена.
pub async fn send(
    env: &Env,
    slot: &Slot,
    path: &Closed,
    (to, data, value): (Address, Bytes, U256),
    keep: Option<SwapGuard>,
    cap: Option<U256>,
) -> GatewayResult<Done> {
    let ctx = &env.ctx;
    let cfg = tx::SendCfg::read(ctx)?;
    let chain_id = chain_seen::ensure(ctx).await?;
    let price = tx_fee::price(env, &[], None).await?;
    if let Some(c) = cap.filter(|c| price.cap() > *c) {
        let why = format!("цена газа транзакции {price} wei выше предела пары maxGasPrice {c} wei — своп не отправлен");
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    let from = slot.from;
    let nonce = slot.nonce(ctx).await?;
    let gas = tx::limit(ctx, from, to, &data, value).await?;
    ctx.bound()?;
    let queue_key = ctx.wallet()?.queue_key;
    let key = signer::signer(ctx)?;
    if key.address() != from {
        return Err(ctx.err(ErrorCode::NotConfigured, "Подписант не совпадает с владельцем очереди транзакции"));
    }
    let call = (TxKind::Call(to), value, data.clone());
    let signed = price.sign(ctx, &key, "Подпись транзакции", chain_id, nonce, gas, call)?;
    let base_need = gas_fund::need_wei(value, price.cap(), gas, None);
    let need = gas_fund::add_native_reserve(ctx, value, base_need)?;
    gas_fund::ensure(ctx, from, need).await?;
    let spend = cycle_guard::SpendIn { base_need, extra_payment: U256::ZERO, value, tip_cost: None, gas, cap: price.cap() };
    cycle_guard::spend(spend)?;
    // Защита могла выключить строителя, пока собирался обмен (closed/guard.rs).
    let lanes: Vec<_> = path.lanes.iter().filter(|l| l.builder.lane(ctx).is_ok()).cloned().collect();
    if lanes.is_empty() {
        return Err(ctx.err(ErrorCode::NotConfigured, "Все строители выключились, пока собирался обмен, — не отправлено"));
    }
    // Голова — после подписи и запросов: цель считается от самой новой.
    let head = env.heads.fresh(ctx)?.number;
    let (first, last) = (head + 1, head + cfg.bundle_max);
    restart_row::write(ctx, &queue_key, nonce, signed.hash, head);
    before_post(ctx)?;
    // Бронь очереди — до первого запроса (как exec/solidly_direct.rs dispatch): вызывающего прервали посреди отправки —
    // очередь стоит с этой транзакцией, а не считается свободной.
    let hold = slot.hold();
    let reserve = hold.halt("Бандл уходит строителям, слежение ещё не началось".into(), nonce, signed.hash);
    queue_store::save(ctx, &reserve).await;
    let sent = bundle::dispatch(ctx, &env.stats, &lanes, &key, &signed.raw, (first, last)).await;
    if !matches!(&sent, Ok(d) if !d.all().is_empty()) {
        // Ни один запрос не ушёл или ясно отказали все: транзакции нет нигде, nonce свободен.
        queue_store::save(ctx, &hold.free()).await;
    }
    let d = sent?;
    let channels = d.all();
    if channels.is_empty() {
        // Итог — «не вошла», а не отказ канала: отказы ядро считает ошибками площадки подряд (core/risk_count.rs), а её
        // прежний канал исправен. Причины отказов — в журнале (closed/bundle.rs).
        let t = Tracked::bare(TxOutcome::NotIncluded, None);
        let chain = chain_tx::chain_tx(signed.hash, nonce, channels, SendMethod::Bundle, &t, None);
        return Ok(Done { chain, receipt: None, cancel: None, tip_bnb: None, cancels: Vec::new() });
    }
    cycle_guard::accepted();
    let sent = sent_log::Sent {
        hash: signed.hash,
        nonce,
        to: TxKind::Call(to),
        data: &data,
        price_wei: price.cap(),
        sent_block: head,
        max_block: last,
        variants: Vec::new(),
    };
    sent_log::sent(ctx, sent, &d).await;
    let follow = Follow { sent_block: head, ..Follow::default() };
    let (hash, task_env, task_follow, hold_out) = (signed.hash, env.clone(), follow.clone(), hold.clone());
    let after = After { ctx, heads: &env.heads, stats: &env.stats, cfg: &cfg, from, nonce, hash, follow: Some(&follow) };
    settle::busy(&after, &hold).await;
    env.allow.clear();
    let watch = track::Watch { env: env.clone(), cfg, hash, nonce, from, blocks: (first, last), channels: channels.clone() };
    let job = tokio::spawn(urgency::scope(urgency::current(), async move {
        let e = &task_env;
        let a = After { ctx: &e.ctx, heads: &e.heads, stats: &e.stats, cfg: &cfg, from, nonce, hash, follow: Some(&task_follow) };
        settle::guarded(&a, &hold, async {
            let t = track::resolve(&watch).await;
            drop(keep);
            settle::settle(&a, &hold, &t).await;
            if let (TxOutcome::Reverted, Some(r)) = (t.outcome, &t.receipt) {
                // Отдельной задачей: разбор строителя не держит итог сделки.
                tokio::spawn(guard::reverted(e.ctx.clone(), e.stats.clone(), hash, r.block_number.to()));
            }
            t
        })
        .await
    }));
    let joined = settle::joined(&after, &hold_out, job).await;
    env.allow.clear();
    let t = joined.unwrap_or_else(|why| Tracked::bare(TxOutcome::Pending, Some(why)));
    let chain = chain_tx::chain_tx(hash, nonce, channels, SendMethod::Bundle, &t, None);
    if let Some(why) = &t.unresolved {
        let text = format!("Исход транзакции {hash} неизвестен ({why}) — очередь кошелька остановлена до ручной проверки");
        let seed = swap_ctx::with_cancels(swap_ctx::seed(&chain, None), &[]);
        return Err(ctx.err(ErrorCode::OutcomeUnknown, text).with_tx(chain).pending(seed));
    }
    Ok(Done { chain, receipt: t.receipt, cancel: None, tip_bnb: None, cancels: Vec::new() })
}
