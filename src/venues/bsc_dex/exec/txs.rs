//! Файл: venues/bsc_dex/exec/txs.rs
//! Что делает: одна транзакция кошелька от начала до итога: каналы (send/mod.rs), цена газа (eth_gasPrice + надбавка,
//! не ниже минимума выбранных каналов), лимит газа (eth_estimateGas — заодно проверка, что вызов не откатится, —
//! плюс запас), подпись (EIP-155, legacy), чаевые (только по просьбе вызывающего — один раз на сделку, к транзакции
//! обмена; и только один канал и бандл), отправка, ожидание итога своим узлом до занятия nonce в блоке.
//! Ожидание идёт в отдельной задаче, которая держит место в очереди кошелька (wallet/nonce.rs, Hold): даже если
//! вызывающий прерван, следующая транзакция кошелька не возьмёт nonce, пока этот не занят (решение 45). Задача трекера
//! упала (паника) или отменена — очередь ОСТАНОВЛЕНА (send/settle.rs guarded / joined), вызывающий получает «исход
//! неизвестен» с «чем найти», как при Pending (решение 231): исход выясняет ядро. В «чем найти» — и хеши отправленных
//! трекером отмен (журнал отмен send/track_util.rs CancelLog): позднее выяснение проверяет и их квитанции.
//! Решение 273: send_capped — с пределом цены газа (пары Solidly с maxGasPrice): цена выше — транзакции нет.
//! Решение 435 (433-д): цена газа и вид транзакции — по модели газа площадки dex.gas_mode (send/tx_price.rs): legacy —
//! как было (gasPrice = eth_gasPrice + надбавка, не ниже минимума каналов; legacy-транзакция); eip1559_l1 — тип 2
//! (maxFeePerGas = база головы × запас + чаевые, quote/gas.rs fees; минимум каналов — по цене, которую заплатит);
//! предел пары и запас на газ — по потолку цены (maxFeePerGas у типа 2). Не задана — транзакция не уходит.
//! Решение 437 (3): send_tipped — чаевые типа 2, выбранные сделкой (доля прибыли), вместо чаевых по режиму.
//! Решение 436 (А): у канала секвенсора с окном channel.cond_time_window_s — условие timestampMax от времени головы
//! (send/sequencer_cond.rs head_time — до отправки). Решение 438: send_tipped — и knownAccounts пулов маршрута цикла
//! (прочитаны на блоке плана, exec/pool_cond_read.rs) — к тому же условию.
//! Денежный шаг круга (settlement_intent): резерв очереди до отправки; отказ всех каналов (ChannelRejected) — резерв
//! снимается (exec/settlement_unsent.rs), как у обычной сделки очередь после отказа свободна.
//! Решение 496: после отправки — запись журнала send.sent с данными (send/sent_log.rs); журнал отмен и блок отправки
//! передаются решению об очереди (send/settle.rs After.follow).
//! Кто вызывает: exec/trade.rs, wallet/transfer.rs; send_capped — exec/executor/trade.rs, exec/cycle_exec.rs.
//! От чего зависит: exec/tx_fee.rs (цена газа по модели, решение 435), exec/chain_tx.rs (факт; газ перевода чаевых — решение 236, дополнение п. 6), exec/swap_ctx.rs (seed — «чем найти» с чаевыми, решение 231), send/*, quote/gas.rs, wallet/signer.rs, wallet/nonce.rs, wallet/inflows.rs, node/heads.rs, num.rs.
//! Настройки: send.* через send/tx.rs (SendCfg — читается до отправки), channel.*.
//!
//! eth_estimateGas, legacy-транзакция EIP-155 — ссылки в send/tx.rs; трекер и отмена — send/track.rs, send/cancel.rs.

use alloy_primitives::{Address, B256, Bytes, TxKind, U256};
use serde_json::{Map, Value};

use crate::core::types::{ChainTx, SendMethod, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayResult};

#[path = "early_root.rs"]
mod early_root;
pub(in crate::venues::bsc_dex) use early_root::{before_post, root_transport_active};

use super::super::ctx::Ctx;
use super::super::node::heads::Heads;
use super::super::num;
use super::super::quote::gas::GasPrice;
use super::super::send::sequencer_cond::Terms;
use super::super::send::settle::{self, After};
use super::super::send::stats::Stats;
use super::super::send::track::{self, Receipt, Tracked, Watch};
use super::super::send::track_util::{CancelLog, Follow, cancels_of};
use super::super::send::tx::{self, SendCfg};
use super::super::send::{self};
use super::super::wallet::inflows::{Inflows, SwapGuard};
use super::super::wallet::nonce::Slot;
use super::super::wallet::signer;
use crate::gateway::urgency as priority;

/// Всё для отправки. Дешёво клонируется.
#[derive(Clone)]
pub struct Env {
    pub ctx: Ctx,
    pub heads: Heads,
    pub stats: Stats,
    pub gas: GasPrice,
    /// Ожидаемые поступления в кошелёк и идущие обмены (wallet/inflows.rs).
    pub inflows: Inflows,
    /// Разрешения кошелька для котировки — очищаются при каждой транзакции кошелька (wallet/allow_cache.rs).
    pub allow: super::super::wallet::allow_cache::Allowances,
    /// Решение 247, п. Б: очереди внеочередных проверок (check/recheck.rs) — откат продажи выхода по minOut ставит
    /// монету в перепроверку налогов (exec/executor/remeasure.rs).
    pub wake: super::super::check::recheck::Recheck,
}

/// Итог транзакции (nonce занят в блоке).
pub struct Done {
    pub chain: ChainTx,
    pub receipt: Option<Receipt>,
    /// Отмена, занявшая nonce (исходная не попала): хеш и квитанция.
    pub cancel: Option<(B256, Receipt)>,
    /// Чаевые, отправленные вместе с транзакцией (BNB; None — не было). В chain.tip_bnb они попадают только при исходе
    /// «в блоке» / «откат»; здесь — всегда, для «чем найти» (решение 231, дополнение: exec/swap_ctx.rs).
    pub tip_bnb: Option<rust_decimal::Decimal>,
    /// Хеши всех отправленных отмен (send/track.rs) — для «чем найти» при «вытеснена» (exec/result.rs,
    /// exec/swap_send.rs): позднее выяснение (resolve_single.rs) проверяет и их квитанции.
    pub cancels: Vec<B256>,
}

/// Отправляет вызов и ждёт, пока его nonce не занят в блоке. Принимает: окружение, место в очереди кошелька, адрес
/// (или TxKind::Create — развёртывание исполнителя, решение 122),
/// данные, сумму BNB (wei), чаевые (true — только для транзакции обмена), отметку «идёт обмен» (wallet/inflows.rs —
/// снимается вместе с местом в очереди, когда nonce занят).
/// Возвращает: Done (итог может быть «откат» / «не попала» / «вытеснена» — решает вызывающий).
/// Ошибки (транзакция не ушла ни в один канал): настройки, нет каналов, eth_estimateGas откатился (текст узла),
/// все каналы ответили отказом. После отправки: OutcomeUnknown с фактом транзакции и «чем найти» — исход не установлен
/// (Pending трекера или слежение прервано паникой / отменой задачи: очередь кошелька остановлена, send/settle.rs).
pub async fn send(
    env: &Env,
    slot: &Slot,
    to: impl Into<TxKind>,
    data: Bytes,
    value: U256,
    with_tip: bool,
    keep: Option<SwapGuard>,
) -> GatewayResult<Done> {
    send_capped(env, slot, (to, data, value), with_tip, keep, None).await
}

/// send с пределом цены газа (решение 273: пары Solidly с maxGasPrice фабрики, exec/solidly_gate.rs). Принимает: как
/// send ((адрес, данные, сумма) — кортежем) и предел, wei (None — без предела). Ошибки: как send; NoRoute — цена газа
/// транзакции выше предела (транзакция не подписана и не отправлена, nonce не занят).
pub async fn send_capped(
    env: &Env,
    slot: &Slot,
    call: (impl Into<TxKind>, Bytes, U256),
    with_tip: bool,
    keep: Option<SwapGuard>,
    cap: Option<U256>,
) -> GatewayResult<Done> {
    send_tipped(env, slot, call, with_tip, keep, cap, (None, None)).await
}

/// send_capped со своими чаевыми типа 2 (решение 437 (3): доля прибыли сделки DEX ↔ DEX, exec/tip_cycle.rs) и
/// условием пулов (решение 438). Принимает: как send_capped и (чаевые, wei за газ — None: по режиму send.tip_mode, у
/// legacy не читаются; knownAccounts пулов маршрута — None: без условия пулов; уходит только вместе с окном канала
/// секвенсора). Ошибки: как send_capped.
pub async fn send_tipped(
    env: &Env,
    slot: &Slot,
    call: (impl Into<TxKind>, Bytes, U256),
    with_tip: bool,
    keep: Option<SwapGuard>,
    cap: Option<U256>,
    fees: (Option<u128>, Option<&Map<String, Value>>),
) -> GatewayResult<Done> {
    // Keep the transport state machine out of every caller that wraps a swap in a task-local scope.
    Box::pin(send_with_gas(
        env,
        slot,
        call,
        with_tip,
        keep,
        GasSource::Node(cap),
        fees,
    ))
    .await
}

use super::super::tokenlon::private_node::Measurement;
enum GasSource<'a> {
    Node(Option<U256>),
    Tokenlon(&'a Measurement),
}

/// Оплата собственной заявки Tokenlon. Подписанные условия проверяет только личный узел кошелька.
pub(in crate::venues::bsc_dex) async fn send_tokenlon(
    env: &Env,
    slot: &Slot,
    call: (Address, Bytes, U256),
    keep: SwapGuard,
    measured: &Measurement,
) -> GatewayResult<Done> {
    Box::pin(send_with_gas(
        env,
        slot,
        call,
        false,
        Some(keep),
        GasSource::Tokenlon(measured),
        (None, None),
    ))
    .await
}

async fn send_with_gas(
    env: &Env,
    slot: &Slot,
    (to, data, value): (impl Into<TxKind>, Bytes, U256),
    with_tip: bool,
    keep: Option<SwapGuard>,
    gas_source: GasSource<'_>,
    (gas_tip, known): (Option<u128>, Option<&Map<String, Value>>),
) -> GatewayResult<Done> {
    let ctx = &env.ctx;
    let cfg = SendCfg::read(ctx)?;
    // Решение 416 (ревью М-1, М-3): chainId сети — dex.evm_chain_id, сверенный с eth_chainId узлов (node/chain_seen.rs),
    // рядом с SendCfg до nonce; им же подписывается отмена (Watch).
    let chain = super::super::node::chain_seen::ensure(ctx).await?;
    let ready = send::select(ctx, &env.stats)?;
    // Решение 497 (R2, К-9): каналы пустой отмены (частные и public) — до отправки исходной (решение 398).
    let cancel_ready = send::select_for(ctx, &env.stats, send::Purpose::EmptyCancel)
        .or_else(|_| send::select(ctx, &env.stats))?;
    let price = super::tx_fee::price(env, &ready, gas_tip).await?;
    if let GasSource::Node(Some(c)) = gas_source
        && price.cap() > c
    {
        let why = format!(
            "цена газа транзакции {price} wei выше предела пары maxGasPrice {c} wei — своп не отправлен"
        );
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    let from = slot.from;
    let to: TxKind = to.into();
    #[cfg(test)]
    send::benchmark_phase("phase.rpc_start");
    let nonce = slot.nonce(ctx).await?;
    let gas = match gas_source {
        GasSource::Tokenlon(measured) => {
            measured.gas_limit(ctx, chain, from, (to, &data, value), price.cap())?
        }
        GasSource::Node(_) => tx::limit(ctx, from, to, &data, value).await?,
    };
    #[cfg(test)]
    send::benchmark_phase("phase.rpc_done");
    // Решение 398: подписант — до отправки (кошелёк счёта и ключ); им же трекер подписывает отмены (Watch::key) — после
    // отправки ключ и маппинг кошельков не читаются.
    ctx.bound()?;
    // Решение 496 / 398: ключ очереди кошелька — до отправки (им трекер пишет хеши отмен в SQLite).
    let queue_key = ctx.wallet()?.queue_key;
    let key = signer::signer(ctx)?;
    if crate::gateway::settlement_intent::active() && key.address() != from {
        return Err(ctx.err(
            ErrorCode::NotConfigured,
            "Подписант не совпадает с владельцем очереди транзакции",
        ));
    }
    let sign = |nonce: u64, gas: u64, call: (TxKind, U256, Bytes)| {
        price.sign(ctx, &key, "Подпись транзакции", chain, nonce, gas, call)
    };
    // Плата L1 OP Stack — отдельное списание сети при любом источнике лимита газа (узел или замер Tokenlon): без неё
    // gas_fund::ensure и резерв считались бы без L1 (аудит 28.11.2026).
    let oracle = (super::super::send::gas_mode::read(ctx)?
        == super::super::send::gas_mode::GasMode::OpStack)
        .then(|| super::super::node::op_fees::Oracle::read(ctx))
        .transpose()?;
    let extra = if let Some(oracle) = oracle {
        let unsigned = price.unsigned(ctx, chain, nonce, gas, (to, value, data.clone()))?;
        let block = env.heads.fresh(ctx)?.number;
        oracle
            .for_tx(ctx, block, gas, unsigned, to == TxKind::Create)
            .await?
    } else {
        U256::ZERO
    };
    let fixed = send::tip(&ready).filter(|_| with_tip);
    let mut plan = if with_tip && fixed.is_none() && oracle.is_none() {
        super::variant_send::Plan::prepare(ctx, &ready, to, &data, price.cap(), from)
    } else {
        None
    };
    let reserved = crate::gateway::settlement_intent::active();
    if let Some(plan) = &mut plan {
        if key.address() != from {
            return Err(ctx.err(
                ErrorCode::NotConfigured,
                "Подписант не совпадает с владельцем очереди транзакции",
            ));
        }
        plan.sign_early(ctx, &key, chain, nonce, gas, value, &data, price);
    }
    #[cfg(test)]
    send::benchmark_phase("phase.sign_start");
    let signed = sign(nonce, gas, (to, value, data.clone()))?;
    #[cfg(test)]
    send::benchmark_phase("phase.sign_done");
    let mut tip_cost = None;
    let mut fixed_recipient = None;
    let mut tip = match fixed {
        Some((tip_to, amount)) => {
            let g = tx::limit(ctx, from, tip_to, &Bytes::new(), amount).await?;
            tip_cost = Some((amount, g));
            fixed_recipient = Some(tip_to);
            let t = sign(nonce + 1, g, (TxKind::Call(tip_to), amount, Bytes::new()))?;
            Some((t, amount))
        }
        None => None,
    };
    // Решение 247, п. З: BNB на газ (value + газ + чаевые с газом их перевода) — до отправки, с понятной причиной;
    // решение 435: по потолку цены (EIP-1559 — gas_limit × maxFeePerGas).
    let need = super::gas_fund::need_wei(value, price.cap(), gas, tip_cost);
    let base_need = need.saturating_add(extra);
    let need = super::gas_fund::add_native_reserve(ctx, value, base_need)?;
    let preclaimed = !reserved && super::direct_claim::pending();
    let mut claim = plan
        .as_ref()
        .filter(|_| !reserved && !preclaimed)
        .map(|plan| {
            early_root::Claim::start(ctx, slot, signed.hash, nonce, plan.inline_snapshot())
        });
    #[cfg(test)]
    send::benchmark_phase("phase.balance_start");
    let have = super::gas_fund::checked_balance(ctx, from, need).await?;
    #[cfg(test)]
    send::benchmark_phase("phase.balance_done");
    let plan = plan.and_then(|plan| {
        let balance = num::to_units(have, num::BNB_DECIMALS)?;
        let floor = plan.funded_floor(ctx, value, base_need, need)?;
        plan.funded(price.cap(), balance.checked_sub(floor)?)
    });
    let extra_payment = plan.as_ref().map_or(U256::ZERO, |p| p.extra_wei);
    let need = need.saturating_add(extra_payment);
    let head = env.heads.fresh(ctx)?;
    // Решение 497 (S1, W2): блок отправки, сделка, запрос и «чем найти» — в строку попыток до отправки (exec/restart_row.rs).
    super::restart_row::write(ctx, &queue_key, nonce, signed.hash, head.number);
    // Решение 436 (А): время головы для условия секвенсора Arbitrum — до отправки (решение 398); каналов с окном
    // channel.cond_time_window_s нет — None, узел не спрашивается.
    let head_time = send::sequencer_cond::head_time(ctx, &env.heads, &ready).await?;
    let settlement = if reserved {
        let fee_only = super::gas_fund::need_wei(U256::ZERO, price.cap(), gas, tip_cost)
            .saturating_add(extra)
            .saturating_add(extra_payment);
        let rfq = super::super::hashflow::marker(ctx, signed.hash, nonce, &ready, need, fee_only)?;
        let other = rfq.is_none();
        let hanji = super::super::hanji::execute::marker(ctx, signed.hash, nonce, &ready, need)?;
        let marker = rfq
            .or(hanji)
            .or(super::settlement_swap::marker(
                ctx,
                signed.hash,
                nonce,
                &ready,
            )?)
            .unwrap_or(crate::gateway::pending::PendingRef {
                nonce: Some(nonce),
                venue_ref: Some(signed.hash.to_string()),
                ..Default::default()
            });
        crate::gateway::settlement_intent::before_send(&marker).await?;
        Some((other, marker))
    } else {
        None
    };
    let commitment = if preclaimed {
        super::direct_claim::confirm(
            ctx,
            from,
            nonce,
            match to {
                TxKind::Call(a) => Some(a),
                TxKind::Create => None,
            },
            value,
            &data,
            fixed.is_some(),
        )
        .await?
    } else {
        None
    };
    let promotion = commitment.map(|i| {
        super::direct_claim::promote(
            ctx,
            i,
            signed.hash,
            plan.as_ref().map(|p| p.inline_snapshot()),
        )
    });
    if (reserved || (preclaimed && promotion.is_none()))
        && let Some(plan) = &plan
    {
        claim = Some(early_root::Claim::start(
            ctx,
            slot,
            signed.hash,
            nonce,
            plan.inline_snapshot(),
        ));
    }
    #[cfg(test)]
    send::benchmark_phase("phase.root_wait_start");
    let family = match &mut claim {
        Some(claim) => claim.ready(ctx).await?,
        None => None,
    };
    #[cfg(test)]
    send::benchmark_phase("phase.root_wait_done");
    #[cfg(test)]
    if let Some(m) = &family {
        const EARLY: [&str; 9] = [
            "phase.signed_at_root.0",
            "phase.signed_at_root.1",
            "phase.signed_at_root.2",
            "phase.signed_at_root.3",
            "phase.signed_at_root.4",
            "phase.signed_at_root.5",
            "phase.signed_at_root.6",
            "phase.signed_at_root.7",
            "phase.signed_at_root.more",
        ];
        send::benchmark_phase(EARLY[m.variants.len().min(EARLY.len() - 1)]);
    }
    let has_family = family.is_some() || promotion.is_some();
    // Решение 497 (R1): замещение — только у транзакции без брони (не денежный шаг, без settlement, без вариантов).
    let plain = settlement.is_none() && !has_family && !reserved;
    if let Some((other, marker)) = settlement {
        if other {
            if !has_family {
                super::settlement_swap::reserve(ctx, slot, signed.hash, nonce).await?;
            }
            super::super::hanji::execute::release_unsent(ctx, slot, &marker, &ready, need).await?;
        } else {
            super::super::hashflow::reserve(ctx, slot, &marker).await?;
        }
    }
    let terms = Terms { head_time, known };
    let max_block = head.number + cfg.bundle_max;
    if let (Some((transfer, amount)), Some(payee)) = (tip.as_ref(), fixed_recipient)
        && let Err(e) = send::legacy_tip::remember(
            ctx,
            (signed.hash, transfer.hash, head.number),
            from,
            nonce + 1,
            payee,
            *amount,
        )
        .await
    {
        // A fixed payment that cannot be reconciled must never leave the wallet.
        // The main signature, ready channels and any swap reservation are still usable.
        tip = None;
        let ctx = ctx.clone();
        tokio::spawn(async move {
            ctx.log(
                crate::storage::journal::Level::Warn,
                "send.fixed_tip_omitted",
                e.message,
                None,
            )
            .await;
        });
    }
    // Both claim.transport and Solidly can wrap this same dispatch. Move only its handle.
    // Решение 497 (E1): первая отправка исходной и подпись операции — для алерта застревания (до подачи в каналы).
    let (sent_at, op) = (chrono::Utc::now(), super::op_label::current());
    // Решение 497 (M1, доделка шага 10): подтверждение газа выше потолка — на все отправки ручной команды, пока
    // человек не ответил «Нет» на повторный вопрос.
    let manual = crate::gateway::exit_scope::uncapped_handle()
        .map(|h| (crate::gateway::exit_scope::deal().unwrap_or_default(), h));
    let outgoing = Box::pin(async {
        if let (Some(plan), Some(adoption)) = (&plan, &promotion) {
            return plan
                .dispatch_family(
                    ctx,
                    &env.stats,
                    &ready,
                    &signed.raw,
                    max_block,
                    terms,
                    adoption.clone(),
                )
                .await;
        }
        if let (Some(plan), Some(manifest)) = (&plan, family.as_ref()) {
            return plan
                .dispatch(
                    ctx,
                    &env.stats,
                    &ready,
                    &signed.raw,
                    max_block,
                    terms,
                    manifest.clone(),
                )
                .await;
        }
        let result = send::dispatch(
            ctx,
            &env.stats,
            &ready,
            &signed.raw,
            tip.as_ref().map(|t| &t.0.raw),
            max_block,
            terms,
        )
        .await;
        let family = match promotion {
            Some(adoption) => Some(adoption.await?),
            None => family,
        };
        if let (Some(m), Err(e)) = (&family, &result)
            && e.code == ErrorCode::ChannelRejected
        {
            send::tip_variants::release_unsent(ctx, m).await?;
        }
        // All candidate payments may have become unaffordable. The bare winner is still fully recoverable.
        result.map(|d| {
            (
                d,
                family.map(|mut m| {
                    m.variants.clear();
                    m
                }),
            )
        })
    });
    let outgoing = async move {
        match claim.filter(|_| has_family) {
            Some(claim) => claim.transport(outgoing).await,
            None => outgoing.await,
        }
    };
    let (d, manifest) =
        if !reserved && !has_family && super::solidly_direct::SENDING.try_with(|_| ()).is_ok() {
            super::solidly_direct::dispatch(ctx, slot, signed.hash, nonce, outgoing).await?
        } else {
            match outgoing.await {
                Ok(d) => d,
                Err(e) if (reserved || has_family) && e.code == ErrorCode::ChannelRejected => {
                    let queue = slot.hold().queue_ref();
                    super::settlement_unsent::release(ctx, &queue, signed.hash, &e.message).await;
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        };
    let method = if ready.iter().all(|r| r.method == SendMethod::Bundle) {
        SendMethod::Bundle
    } else {
        SendMethod::Single
    };
    let channels = d.all();
    let cancel_log = CancelLog::default();
    // Решение 496: журнал отмен и блок отправки — решению об очереди (остановка следит и за отменами; send.final).
    let follow = Follow {
        cancels: cancel_log.clone(),
        sent_block: head.number,
        resend: Default::default(),
    };
    let sent = send::sent_log::Sent {
        hash: signed.hash,
        nonce,
        to,
        data: &data,
        price_wei: price.cap(),
        sent_block: head.number,
        max_block,
        variants: manifest.as_ref().map(|m| m.hashes()).unwrap_or_default(),
    };
    send::sent_log::sent(ctx, sent, &d).await;
    let hold = slot.hold();
    let subs_log: std::sync::Arc<std::sync::Mutex<Vec<alloy_primitives::B256>>> =
        Default::default();
    let watch = Watch {
        ctx: ctx.clone(),
        heads: env.heads.clone(),
        stats: env.stats.clone(),
        ready,
        cancel_ready,
        cfg,
        hash: signed.hash,
        variants: manifest.clone(),
        nonce,
        from,
        price,
        sent_block: head.number,
        channels: channels.clone(),
        lanes: d.lanes.clone(),
        cancels: cancel_log.clone(),
        replace: if plain && manifest.is_none() {
            super::replace::current()
        } else {
            None
        },
        subs: subs_log.clone(),
        key,
        chain_id: chain,
        op_oracle: oracle,
        queue: hold.queue_ref(),
        resend: follow.resend.clone(),
        queue_key,
        sent_at,
        op,
        manual,
        gas: env.gas.clone(),
    };
    let after = After {
        ctx,
        heads: &env.heads,
        stats: &env.stats,
        cfg: &cfg,
        from,
        nonce,
        hash: signed.hash,
        follow: Some(&follow),
    };
    settle::busy(&after, &hold).await;
    // Транзакция ушла — разрешения кошелька могли измениться (approve, обмен списывает разрешение).
    env.allow.clear();
    let (task_ctx, task_heads, task_stats) = (ctx.clone(), env.heads.clone(), env.stats.clone());
    let hash = signed.hash;
    // Удержание вызывающего: если задача трекера упадёт мимо своей защиты или будет отменена, очередь остановит он
    // (send/settle.rs joined), пока место ещё держится.
    let hold_out = hold.clone();
    // Слежение за транзакцией — тем же классом срочности, что и отправка (gateway/urgency.rs: задача tokio класс не наследует).
    let class = priority::current();
    let check_manifest = manifest.clone();
    let task_follow = follow.clone();
    let job = tokio::spawn(priority::scope(class, async move {
        let a = After {
            ctx: &task_ctx,
            heads: &task_heads,
            stats: &task_stats,
            cfg: &cfg,
            from,
            nonce,
            hash,
            follow: Some(&task_follow),
        };
        // Паника внутри слежения — очередь остановлена здесь же, удержанием задачи (send/settle.rs guarded): даже если
        // вызывающий уже прерван, следующая транзакция поверх не уйдёт.
        settle::guarded(&a, &hold, async {
            let mut t = track::resolve(watch).await;
            if let (Some(m), Some(r)) = (&check_manifest, &t.receipt) {
                let mut fact = super::chain_tx::chain_tx(hash, nonce, vec![], method, &t, None);
                if let Err(why) = m.apply(r, &mut fact) {
                    t = Tracked::bare(TxOutcome::Pending, Some(why));
                }
            }
            if let Some(m) = &check_manifest {
                let receipt = t
                    .receipt
                    .as_ref()
                    .map(|r| (r, None))
                    .or_else(|| t.cancel.as_ref().map(|(h, r)| (r, Some(*h))));
                if let Some((r, cancel)) = receipt
                    && let Err(e) =
                        send::tip_variants::record_canonical(&task_ctx, m, r, cancel).await
                {
                    t = Tracked::bare(TxOutcome::Pending, Some(e.message));
                }
            }
            drop(keep);
            settle::settle(&a, &hold, &t).await;
            t
        })
        .await
    }));
    let joined = settle::joined(&after, &hold_out, job).await;
    env.allow.clear();
    // Слежение прервано (паника, отмена) — исход не установлен, очередь уже остановлена: дальше как при Pending —
    // «исход неизвестен» с «чем найти» (хеш, nonce, чаевые), исход выясняет ядро (решение 231).
    let t = joined.unwrap_or_else(|why| Tracked::bare(TxOutcome::Pending, Some(why)));
    let tip_hash = tip.as_ref().map(|(s, _)| s.hash);
    let tip_bnb = tip.and_then(|(_, a)| num::to_decimal(a, num::BNB_DECIMALS));
    let cancels = cancels_of(&cancel_log);
    // Решение 497 (R1, spec-Q §2.1.4 п. 6): факт несёт хеш ВОШЕДШЕЙ попытки (исходная или замещение) — по квитанции.
    let landed = t
        .receipt
        .as_ref()
        .and_then(|r| r.transaction_hash)
        .filter(|h| {
            subs_log
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains(h)
        })
        .unwrap_or(signed.hash);
    let mut chain = super::chain_tx::chain_tx(landed, nonce, channels, method, &t, tip_bnb);
    // Решение 236, дополнение п. 6: чаевые — отдельная транзакция (nonce + 1); её хеш — в факт (позднее выяснение).
    chain.tip_hash = tip_hash;
    if let Some(why) = &t.unresolved {
        // Решение 231 (дополнение): чаевые — в «чем найти» (в chain.tip_bnb их нет), чтобы итог свопа по квитанции совпал
        // с обычным путём (exec/swap_rebuild.rs); хеши отмен — тоже: nonce могла занять отмена (resolve_single.rs).
        let seed = super::swap_ctx::with_cancels(super::swap_ctx::seed(&chain, tip_bnb), &cancels);
        return Err(ctx
            .err(
                ErrorCode::OutcomeUnknown,
                format!("Исход транзакции {} неизвестен ({why}) — очередь кошелька остановлена до ручной проверки", signed.hash),
            )
            .with_tx(chain)
            .pending(seed));
    }
    if let (Some(m), Some(r)) = (&manifest, &t.receipt) {
        // The same receipt was verified before the wallet queue was released.
        m.apply(r, &mut chain)
            .map_err(|why| ctx.err(ErrorCode::OutcomeUnknown, why))?;
    }
    let chain = if manifest.is_some() {
        chain
    } else {
        super::chain_tx::tip_gas(ctx, chain, tip_bnb).await
    };
    Ok(Done {
        // Чаевые в блоке — газ их перевода по квитанции (chain_tx.rs tip_gas), в затраты сделки (core/deal_gas.rs).
        chain,
        receipt: t.receipt,
        cancel: t.cancel,
        tip_bnb,
        cancels,
    })
}
