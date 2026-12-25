//! Файл: venues/bsc_dex/exec/bundle_send.rs
//! Что делает: отправка собранного бандла свопов (exec/bundle.rs, решение 84). Вызывается боевым путём графа
//! (exec/bundle_trade.rs) с местом в очереди кошелька Slot. Шаги: (1) симуляция всего упорядоченного бандла
//! eth_simulateV1 на своём узле (check/simulate.rs; время блока — голова + 1 с, решение 127) — видит эффект ноги N на ногу N+1 (межтранзакционная передача) и
//! валидирует порядок; откат любого шага → не отправляем; попутно газ и кумулятивные базы BALANCE_CHECK (exec/bundle_sim.rs);
//! (1б) продажа нативной монеты сети (решение 122 R3) — резерв на газ не тратится (exec/bundle_native.rs::reserve_ok);
//! (2) проверка «кто меняет» (решение 59) по событиям симуляции — чужой пул исключается; (3) цена газа — как у одиночной;
//! (4) подпись по очереди (exec/bundle_sim.rs); (5) отправка одним бандлом через бандл-каналы (send/mod.rs dispatch_slice →
//! eth_sendBundle, revertingTxHashes пуст = всё-или-ничего, maxBlockNumber = голова + send.bundle_max_blocks);
//! (6) ожидание блока и settle очереди — в ОТДЕЛЬНОЙ задаче, держащей место в очереди (Hold), как у одиночной
//! (exec/txs.rs, решение 45): даже если вызывающий прерван в середине ожидания, место держится до установленного итога.
//! Приватный all-or-nothing бандл истекает по maxBlockNumber (газ не тратится, решение 40): «не попал в блок» —
//! УСТАНОВЛЕННЫЙ исход с НЕзанятым nonce → очередь свободна сразу (settle::settle_bundle), следующая транзакция берёт
//! тот же первый nonce; очередь НЕ останавливается по таймауту (ревью #82). Отмен у бандла нет.
//! Этапы шлют уведомления жизненного цикла (exec/bundle_notify.rs, 80.8c-iii, только отображение): симуляция прошла/
//! откатилась, отправлен (каналы + maxBlockNumber), включён (блок + хеши) / не попал в блок (истёк — очередь свободна).
//! Решение 299: send.bundle_skip_single = да — одиночные каналы исключаются из этой отправки (send/bundle_pick.rs),
//! граница газа — по бандловым каналам; исключённые — в журнале (send.bundle_skip_single) и в bundle.sent.
//! Классику/одиночную отправку не трогает. Решение 271 (дополнение): после отправки и после итога — очистка памяти
//! разрешений котировки (env.allow, wallet/allow_cache.rs), как exec/txs.rs.
//! Решение 233: итог не установлен за send.queue_max_wait_s (Pending: узел молчал, квитанции не читались — бандл мог
//! попасть позже) — очередь остановлена, а вызывающий получает «исход неизвестен» с «чем найти» (exec/bundle_ref.rs:
//! хеши всех транзакций, первый nonce, maxBlockNumber — Sent.max_block), не «не попал в блок». Так же — если задача
//! трекера упала (паника) или отменена: очередь остановлена (send/settle.rs guarded / joined), итог — Pending с причиной.
//! Кто вызывает: exec/bundle_trade.rs; тесты.
//! От чего зависит: exec/bundle.rs, exec/bundle_sim.rs, exec/bundle_notify.rs, exec/txs.rs (Env), check/{simulate,emitter}.rs,
//! send/{mod,receipt,settle,track_util}.rs, wallet/nonce.rs, wallet/signer.rs, node/heads.rs, gateway/urgency.rs.
//! Настройки: send.gas_limit_margin_pct, send.bundle_max_blocks, send.queue_max_wait_s, feed.stale_after_ms [bsc_dex]
//! (через SendCfg), send.bundle_skip_single [bsc_dex] (через send/bundle_pick.rs); цена газа — через quote/gas.rs;
//! каналы — channel.* (bundle).

use std::time::Instant;

use alloy_primitives::{B256, Bytes};

use crate::core::types::TxOutcome;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::urgency as priority;
use crate::storage::journal::Level;

use super::super::check::simulate::{self, SimLog};
use super::super::check::{emitter, sim_base};
use super::super::ctx::Ctx;
use super::super::node::heads::Heads;
use super::super::pools::registry::Entry;
use super::super::send::receipt::{self, Receipt};
use super::super::send::settle::{self, After};
use super::super::send::track_util::{self, Quiet, Tracked};
use super::super::send::tx::SendCfg;
use super::super::send::tx_price::TxPrice;
use super::super::send::{self};
use super::super::wallet::nonce::Slot;
use super::super::wallet::signer;
use super::bundle::Bundle;
use super::bundle_notify;
use super::bundle_sim::{build_sim, collect, sign_txs};
use super::txs::Env;

/// Итог отправки бандла.
pub struct Sent {
    /// Хеши транзакций бандла по порядку.
    pub hashes: Vec<B256>,
    /// Каналы, где бандл может быть (приняли или не ответили ясно).
    pub channels: Vec<String>,
    /// Попадание в блок по своему узлу.
    pub tracked: Tracked,
    /// Квитанции всех транзакций бандла (только если попал в блок) — для факта сделки (exec/bundle_trade.rs).
    pub receipts: Vec<Receipt>,
    /// maxBlockNumber бандла — для «чем найти» при неизвестном исходе (exec/bundle_ref.rs, решение 233).
    pub max_block: u64,
}

/// Отправляет собранный бандл, занимая очередь кошелька местом `slot` (nonce в бандле уже проставлены от slot.nonce).
/// Шаги: симуляция всего бандла (газ + кумулятивные базы BALANCE_CHECK + проверка «кто меняет», решение 59) → подпись
/// по очереди → очередь «ждёт итога» (settle::busy) → отправка одним eth_sendBundle через бандл-каналы → ожидание блока
/// и settle очереди в отдельной задаче-трекере (держит Hold). Принимает: окружение, место в очереди, бандл, пулы
/// маршрута (для решения 59). Возвращает: итог с квитанциями; слежение прервано — итог Pending с причиной, очередь остановлена
/// (send/settle.rs guarded / joined). Ошибки: NotConfigured, NoRoute/StaleData (симуляция), ChannelRejected, узел, Internal (подпись).
pub async fn send(
    env: &Env,
    slot: &Slot,
    bundle: &Bundle,
    entries: &[&Entry],
) -> GatewayResult<Sent> {
    let ctx = &env.ctx;
    let cfg = SendCfg::read(ctx)?;
    // Решение 416 (ревью М-1, М-3): сеть сверена с dex.evm_chain_id до подписи. Решение 670: в Ethereum бандла свопов нет.
    if super::super::node::chain_seen::ensure(ctx).await? == crate::settings::evm_profiles::ETHEREUM_MAINNET {
        return Err(ctx.err(ErrorCode::NotApplicable, "обмен Ethereum уходит только строителям (closed/path.rs), бандл свопов — нет"));
    }
    // Решение 299: при send.bundle_skip_single = да — только бандловые каналы (одиночные исключены), иначе все как есть.
    let picked = send::bundle_pick::pick(ctx, send::select(ctx, &env.stats)?)?;
    let ready = picked.ready;
    let wallet = slot.from;
    // Решение 435 (433-д): бандл — legacy-ценой; у сети типа 2 бандлов нет — отказ до симуляции и подписи.
    let price = super::tx_fee::price(env, &ready, None).await?;
    super::tip_gate::sending(ctx, &price, super::tip_gate::least(entries.iter().copied()))?;
    let price = match price {
        TxPrice::Legacy(p) => p,
        TxPrice::Eip1559(..) => {
            // Аудит 28.11.2026: в тексте — фактическая dex.gas_mode (та же причина — quote/graph_exec.rs bundle_gas_ok).
            let why = super::super::quote::graph_exec::bundle_gas_ok(ctx)
                .err()
                .unwrap_or_else(|| "бандл не отправляется: цена газа не legacy".to_string());
            return Err(ctx.err(ErrorCode::NotApplicable, why));
        }
    };
    // Решение 127: симулированный блок — время головы + 1 с (check/sim_base.rs), срок бандла dex.deadline_s не раздувается.
    let (at, _now) = sim_base::head(ctx, &env.heads).await?;
    let margin = ctx.dec("send.gas_limit_margin_pct")?;
    // Одна симуляция всего упорядоченного бандла: газ, кумулятивные базы BALANCE_CHECK и события обмена.
    let plan = build_sim(bundle, wallet);
    let res = match simulate::run_valued(ctx, &plan.calls, &plan.values, at).await {
        Ok(r) => r,
        Err(e) => {
            bundle_notify::sim_reverted(&env.stats, ctx, &e.message);
            return Err(e);
        }
    };
    let (limits, bases) = match collect(ctx, &res, &plan, margin) {
        Ok(v) => v,
        Err(e) => {
            bundle_notify::sim_reverted(&env.stats, ctx, &e.message);
            return Err(super::ur_short::with_data(&res, e));
        }
    };
    // Решение 122 R3: продажа нативной монеты — value свопов + газ всех транзакций только сверх резерва risk.min_bnb_balance.
    super::bundle_native::reserve_ok(ctx, wallet, bundle, &limits, price).await?;
    // Решение 59 («кто меняет»): событие обмена — только от пулов маршрута; чужой пул исключается, сделки нет.
    let logs: Vec<SimLog> = res.iter().flat_map(|r| r.logs.clone()).collect();
    if let Err(w) = emitter::check(ctx, entries, &logs).await {
        bundle_notify::sim_reverted(&env.stats, ctx, &w);
        return Err(ctx.err(ErrorCode::NoRoute, w));
    }
    bundle_notify::simulated(&env.stats, ctx, bundle.swaps);
    let s = signer::signer(ctx)?;
    let signed = sign_txs(ctx, &s, bundle, price, &limits, &bases)?;
    // Решение 573 (К1): резерв худшего убытка сделки цикла до подачи бандла — Σ лимитов × цена бандла (считает ядро,
    // core/day_reserve.rs); вне области cycle_guard (бандлы CEX↔DEX) — только чтение task_local, сумма не считается.
    if crate::gateway::cycle_guard::active() {
        let z = alloy_primitives::U256::ZERO;
        let gas = limits.iter().sum::<u64>();
        let x = crate::gateway::cycle_guard::SpendIn { base_need: z, extra_payment: z, value: z, tip_cost: None, gas, cap: price };
        crate::gateway::cycle_guard::spend(x)?;
    }
    let head = env.heads.fresh(ctx)?;
    let max_block = head.number + cfg.bundle_max;
    let raw: Vec<Bytes> = signed.iter().map(|t| t.raw.clone()).collect();
    // spec-K К-1: каналы с пределом числа транзакций бандла меньше этого бандла — исключаются (журнал).
    let (ready, over) = send::bundle_pick::fit(ctx, ready, raw.len())?;
    if !over.is_empty() {
        ctx.log(crate::storage::journal::Level::Info, "send.bundle_too_large", over.join("; "), None).await;
    }
    let outgoing = send::dispatch_slice(ctx, &env.stats, &ready, &raw, max_block);
    let dispatched = if entries.iter().any(|e| e.family.direct_module()) {
        let last = signed
            .last()
            .ok_or_else(|| ctx.err(ErrorCode::Internal, "Пустой подписанный бандл"))?;
        super::solidly_direct::dispatch(
            ctx,
            slot,
            last.hash,
            bundle.first_nonce + signed.len() as u64 - 1,
            outgoing,
        )
        .await?
    } else {
        outgoing.await?
    };
    // Решение 573 (К4, Л2): бандл отправлен (и при неясном ответе каналов) — сигнал сделке цикла; вне области — ничего.
    crate::gateway::cycle_guard::accepted();
    if !picked.skipped.is_empty() {
        let text = format!(
            "бандл отправлен только в бандловые каналы ({}); одиночные исключены (send.bundle_skip_single): {}",
            dispatched.all().join(", "),
            picked.skipped.join(", ")
        );
        ctx.log(Level::Info, "send.bundle_skip_single", text, None)
            .await;
    }
    bundle_notify::sent(
        &env.stats,
        ctx,
        &dispatched.all(),
        &picked.skipped,
        max_block,
    );
    let hashes: Vec<B256> = signed.iter().map(|t| t.hash).collect();
    // Решение 496: запись журнала send.sent с данными (время и блок отправки бандла).
    let blocks = (head.number, max_block);
    send::sent_log::sent_bundle(ctx, &hashes, bundle.first_nonce, price, blocks, &dispatched).await;
    // Очередь кошелька: ждёт итога по последнему nonce бандла (решение 45). Отмен нет — приватный бандл истекает.
    let last_nonce = bundle.first_nonce + (signed.len() as u64) - 1;
    let repr = *hashes.last().unwrap_or(&B256::ZERO);
    let hold = slot.hold();
    let after = After {
        ctx,
        heads: &env.heads,
        stats: &env.stats,
        cfg: &cfg,
        from: wallet,
        nonce: last_nonce,
        hash: repr,
        follow: None,
    };
    settle::busy(&after, &hold).await;
    // Решение 271 (дополнение): бандл ушёл — разрешения кошелька могли измениться (approve в бандле, обмен списывает
    // разрешение) — память котировки очищается, как у одиночной (exec/txs.rs).
    env.allow.clear();
    // Ожидание итога и settle — в отдельной задаче, держащей Hold (как у одиночной, exec/txs.rs, решение 45): место в
    // очереди не освобождается, пока итог не установлен, даже если вызывающий прерван.
    let (task_ctx, task_heads, task_stats) = (ctx.clone(), env.heads.clone(), env.stats.clone());
    let task_hashes = hashes.clone();
    let first_nonce = bundle.first_nonce;
    // Удержание вызывающего: задача упала мимо своей защиты или отменена — очередь останавливает он (settle::joined).
    let hold_out = hold.clone();
    let class = priority::current();
    let job = tokio::spawn(priority::scope(class, async move {
        let a = After {
            ctx: &task_ctx,
            heads: &task_heads,
            stats: &task_stats,
            cfg: &cfg,
            from: wallet,
            nonce: last_nonce,
            hash: repr,
            follow: None,
        };
        // Паника внутри слежения — очередь остановлена здесь же, удержанием задачи (send/settle.rs guarded).
        settle::guarded(&a, &hold, async {
            let tracked = confirm(&task_ctx, &task_heads, &cfg, &task_hashes, (max_block, wallet, first_nonce)).await;
            // Уведомления жизненного цикла (только отображение, итог/очередь не меняем): включён / не попал в блок.
            match tracked.outcome {
                TxOutcome::Included => {
                    let block = tracked.receipt.as_ref().map(|r| r.block_number.to::<u64>());
                    bundle_notify::included(&task_stats, &task_ctx, &task_hashes, block);
                }
                TxOutcome::NotIncluded => {
                    bundle_notify::not_included(&task_stats, &task_ctx, max_block);
                }
                _ => {}
            }
            let receipts = if tracked.outcome == TxOutcome::Included {
                all_receipts(&task_ctx, &task_hashes).await
            } else {
                Vec::new()
            };
            settle::settle_bundle(&a, &hold, &tracked).await;
            (tracked, receipts)
        })
        .await
    }));
    // Слежение прервано (паника, отмена) — исход не установлен, очередь уже остановлена последней транзакцией бандла:
    // дальше как при Pending — «исход неизвестен» с «чем найти» бандла (exec/bundle_ref.rs, решение 233).
    let (tracked, receipts) = settle::joined(&after, &hold_out, job)
        .await
        .unwrap_or_else(|why| (Tracked::bare(TxOutcome::Pending, Some(why)), Vec::new()));
    // Итог бандла (в блоке / не попал / неизвестен) — память разрешений снова очищается, как у одиночной (exec/txs.rs).
    env.allow.clear();
    Ok(Sent {
        hashes,
        channels: dispatched.all(),
        tracked,
        receipts,
        max_block,
    })
}

/// Квитанции всех транзакций бандла (бандл атомарен — при попадании в блок есть все). Пропавшие пропускаются (решает
/// вызывающий по числу). Ошибок нет — сбой узла по хешу = нет квитанции.
async fn all_receipts(ctx: &Ctx, hashes: &[B256]) -> Vec<Receipt> {
    let mut out = Vec::with_capacity(hashes.len());
    for h in hashes {
        if let Ok(Some((_, r))) = receipt::find(ctx, std::slice::from_ref(h)).await {
            out.push(r);
        }
    }
    out
}

/// Ждёт попадания бандла в блок своим узлом (решение 42) без отмен: приватный бандл с maxBlockNumber истекает сам —
/// прошёл предел блока, квитанции нет → NotIncluded (газ не потрачен, решение 40). Принимает: хеши бандла, предел блока.
/// Возвращает: итог. Ошибок нет — сбои узла повторяются; итог не установлен за send.queue_max_wait_s → Pending
/// (у вызывающего — «исход неизвестен», решение 233). Сбой чтения квитанции на блоке — проверка предела пропускается:
/// отсутствие квитанции не подтверждено.
async fn confirm(
    ctx: &Ctx,
    heads: &Heads,
    cfg: &SendCfg,
    hashes: &[B256],
    (max_block, wallet, first_nonce): (u64, alloy_primitives::Address, u64),
) -> Tracked {
    let started = Instant::now();
    let mut rx = track_util::heads_rx(heads);
    let repr = hashes.first().copied().unwrap_or_default();
    let mut quiet = Quiet::new(ctx, repr);
    loop {
        if started.elapsed() > cfg.queue_max_wait {
            let why = format!(
                "итог бандла не установлен за send.queue_max_wait_s: {}",
                quiet.reason()
            );
            return Tracked::bare(TxOutcome::Pending, Some(why));
        }
        let Some(head) = track_util::next_head(&mut rx, cfg, &mut quiet).await else {
            continue;
        };
        match receipt::find(ctx, hashes).await {
            Ok(Some((_, r))) => {
                let ok = r.status == alloy_primitives::U64::from(1u8);
                return Tracked {
                    outcome: if ok {
                        TxOutcome::Included
                    } else {
                        TxOutcome::Reverted
                    },
                    receipt: Some(r),
                    cancel: None,
                    unresolved: None,
                };
            }
            Ok(None) => quiet.ok("receipt").await,
            Err(e) => {
                quiet
                    .warn(
                        "receipt",
                        format!("квитанция бандла не прочитана: {}", e.message),
                    )
                    .await;
                continue;
            }
        }
        if head > max_block {
            // Решение 497 (Q5): срок бандла вышел — nonce кошелька на блоке «голова − send.replaced_confirm_blocks»:
            // не занят — «не попал» (как раньше); занят — квитанции ещё раз, нашей нет — исход неизвестен (решение 233).
            let tag = format!("{:#x}", head.saturating_sub(cfg.replaced_confirm));
            match super::super::node::rpc::call::<alloy_primitives::U64>(ctx, "eth_getTransactionCount", serde_json::json!([wallet, tag])).await {
                Ok(n) if n.to::<u64>() <= first_nonce => return Tracked::bare(TxOutcome::NotIncluded, None),
                Ok(_) => {
                    if let Ok(Some((_, r))) = receipt::find(ctx, hashes).await {
                        let ok = r.status == alloy_primitives::U64::from(1u8);
                        let outcome = if ok { TxOutcome::Included } else { TxOutcome::Reverted };
                        return Tracked { outcome, receipt: Some(r), cancel: None, unresolved: None };
                    }
                    let why = format!("срок бандла вышел, nonce {first_nonce} кошелька занят, квитанций бандла нет");
                    return Tracked::bare(TxOutcome::Pending, Some(why));
                }
                Err(e) => {
                    quiet.warn("nonce", format!("nonce кошелька не прочитан: {}", e.message)).await;
                    continue;
                }
            }
        }
    }
}
