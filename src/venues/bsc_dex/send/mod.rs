//! Файл: venues/bsc_dex/send/mod.rs
//! Что делает: отправка подписанной транзакции в сеть через каналы (решения 33, 41–45): выбор готовых каналов,
//! правила (открытый канал — только один и не вместе с закрытыми; несколько закрытых — параллельно и без чаевых),
//! нижняя граница цены газа по выбранным каналам, параллельная отправка одной и той же транзакции, счётчики.
//! Каждый канал — свой файл по своей официальной документации; общий вид — channel.rs, отправка — ready.rs.
//! Решение 154: ни один канал не принял — свой узел проверяет, что транзакции нет ни в блоке, ни в пуле (absent.rs);
//! только тогда ChannelRejected, иначе транзакция считается отправленной «без ясного ответа» и идёт к трекеру.
//! Решение 299: send.bundle_skip_single = да — одиночные каналы исключаются из отправки бандла (send/bundle_pick.rs).
//! Решение 303, дополнение (журнал): строка send.channel_rejected по каналу — с данными ошибки канала, расшифровкой
//! Permit2, хешем транзакции и пределом блока бандла (reject_log.rs).
//! Решение 436: dispatch передаёт каналу время головы — секвенсор Arbitrum с окном шлёт условную отправку
//! (send/sequencer_cond.rs); бандл (dispatch_slice) — без условия.
//! Кто вызывает: exec/*, wallet/transfer.rs, mod.rs (send_channels, check_send_channel).
//! От чего зависит: файлы этой папки, ctx.rs.
//! Настройки: channel.* [канал], send.* [bsc_dex].
//!
//! Параллельная отправка одной подписанной транзакции официально нигде не запрещена; один хеш и один nonce — в блок
//! попадёт не больше одной копии (research/flow/bsc_send.md, раздел 4; bsc_builders.md, раздел 8). Чаевые — перевод
//! на адрес своего билдера, поэтому только при отправке в один канал (48 Club: бандл с переводом другому билдеру —
//! ошибка 4851).

pub mod absent;
pub mod blink;
pub mod blockrazor;
pub mod blockrazor_builder;
pub mod bloxroute_cloud;
pub mod bloxroute_protect;
pub mod bundle_pick;
pub mod cancel;
pub mod canonical_receipt;
pub mod channel;
pub mod channels;
pub mod check;
pub mod club48;
pub mod dispatch_early;
pub mod drop_wait;
pub mod flashblock;
pub mod gas_feed;
pub mod gas_mode;
pub mod jetbuilder;
pub mod l1_unused;
pub mod ladder;
pub(crate) mod legacy_tip;
pub mod matrix_plan;
pub mod mev_guard;
pub(in crate::venues::bsc_dex) mod mined_nonce;
pub mod nodereal;
pub mod nodereal_api;
pub mod pool_cond_mode;
pub mod public;
pub mod ready;
pub mod receipt;
pub mod reject_kind;
pub mod reject_log;
pub mod replace_step;
pub mod sent_log;
pub mod seq_opts;
pub mod sequencer;
pub mod sequencer_cond;
pub mod settle;
pub mod stall_emit;
pub mod stats;
pub mod tip_gas;
pub mod tip_guard;
pub mod tip_mode;
pub mod tip_variants;
pub mod track;
pub mod track_l1;
pub mod track_look;
pub mod track_step;
pub mod track_util;
pub mod tx;
pub mod tx_1559;
pub mod tx_price;

use alloy_primitives::{Bytes, U256};
use futures_util::future::join_all;

use crate::core::types::SendMethod;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::ctx::Ctx;
use ready::Ready;
use sequencer_cond::Terms;
use stats::Stats;

/// Решение 497 (R2, spec-K К-9): цель отправки. Deal — сделка, замещение, approve, перевод: в public не идёт никогда,
/// если в каталоге площадки есть частный канал. EmptyCancel — пустая отмена (перевод 0 себе): частные каналы и public.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Deal,
    EmptyCancel,
}

/// Готовые каналы для сделки (Purpose::Deal) — прежняя подпись для всех вызывающих сделок. Ошибки: как select_for.
pub fn select(ctx: &Ctx, stats: &Stats) -> GatewayResult<Vec<Ready>> {
    select_for(ctx, stats, Purpose::Deal)
}

/// Готовые каналы для цели (решения 33, 497 R2). Deal: площадка с частными каналами в каталоге — public исключён
/// всегда, готовых частных нет — NotConfigured; площадка без частных (Base, Ethereum) — как раньше (открытый один).
/// EmptyCancel: частные и готовый public вместе. Ошибки: NotConfigured — нет готового канала для цели или (Deal, без
/// частных в каталоге) открытый включён не один.
pub fn select_for(ctx: &Ctx, stats: &Stats, purpose: Purpose) -> GatewayResult<Vec<Ready>> {
    let mut ready = Vec::new();
    // Решение 435 (433-е): только каналы сети этой площадки DEX (send/channels.rs serves).
    for ch in channels::of(ctx) {
        // spec-K К-2: смена состояния чаевых канала — журнал, уведомление, экран (send/tip_guard.rs).
        if ch.tips {
            tip_guard::observe(ctx, stats, ch.id);
        }
        match ready::prepare(ctx, ch) {
            Ok(r) => ready.push(r),
            Err(state) => {
                if stats
                    .get(ch.id, crate::core::types::ChannelState::Ready)
                    .state
                    != state
                {
                    stats.update(ch.id, |s| s.state = state);
                }
            }
        }
    }
    let has_private = channels::of(ctx).any(|c| c.private);
    if has_private && purpose == Purpose::Deal {
        ready.retain(|r| r.ch.private);
        if ready.is_empty() {
            return Err(ctx.err(ErrorCode::NotConfigured, "Нет готового частного канала: сделки в публичный пул не отправляются (решение 33; public — только для пустых отмен, решение 497)"));
        }
        return Ok(ready);
    }
    if has_private {
        // Пустая отмена: частные и public вместе (решение 497 R2).
        if ready.is_empty() {
            return Err(ctx.err(ErrorCode::NotConfigured, "Нет ни одного готового канала для отмены (channel.enabled, адрес, способ, минимум газа, ключ)"));
        }
        return Ok(ready);
    }
    let public = ready.iter().filter(|r| !r.ch.private).count();
    if public > 0 && ready.len() > 1 {
        return Err(ctx.err(ErrorCode::NotConfigured, "Открытый канал включён вместе с другими — по решению 33 открытая отправка только одна и не вместе с закрытыми"));
    }
    if ready.is_empty() {
        return Err(ctx.err(ErrorCode::NotConfigured, "Нет ни одного готового канала отправки (channel.enabled, адрес, способ, минимум газа, ключ)"));
    }
    Ok(ready)
}

/// Нижняя граница цены газа: наибольший минимум выбранных каналов (решение 44); каналов нет — границы нет (0).
/// Ошибок нет.
pub fn gas_floor(ready: &[Ready]) -> U256 {
    ready
        .iter()
        .map(|r| r.min_gas_wei)
        .fold(U256::ZERO, U256::max)
}

/// Чаевые разрешены: ровно один канал, бандл, чаевые включены. Возвращает адрес и сумму (wei).
pub fn tip(ready: &[Ready]) -> Option<(alloy_primitives::Address, U256)> {
    match ready {
        [r] if r.method == SendMethod::Bundle => r.tip,
        _ => None,
    }
}

/// Итог отправки в каналы.
#[derive(Debug, Clone, Default)]
pub struct Dispatched {
    /// Каналы, которые приняли транзакцию.
    pub accepted: Vec<String>,
    /// Каналы без ясного ответа (таймаут, обрыв, ответ не разобран): транзакция могла дойти и попасть в блок.
    pub uncertain: Vec<String>,
    /// Решение 496: время ответа каждого канала на эту отправку, мс (для журнала send.sent и измерений отмены).
    pub ms: Vec<(String, u64)>,
    /// Решение 497 (К-4): отправка вернулась после первого принявшего канала — ручка полос: поздние ответы остальных
    /// каналов дописываются сюда (и в счётчики, журнал). None — ждали всех, как раньше.
    pub lanes: Option<dispatch_early::Accepted>,
}

impl Dispatched {
    /// Все каналы, где транзакция может быть. Ошибок нет.
    pub fn all(&self) -> Vec<String> {
        self.accepted
            .iter()
            .chain(&self.uncertain)
            .cloned()
            .collect()
    }
}

pub(super) struct ChannelAttempt {
    id: &'static str,
    method: SendMethod,
    started_at: Option<chrono::DateTime<chrono::Utc>>,
    variant_payload: Option<Bytes>,
    result: GatewayResult<()>,
    /// Решение 496: сколько канал отвечал, мс.
    ms: u64,
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static MEASURE_POSTS: std::sync::Mutex<Vec<(&'static str,chrono::DateTime<chrono::Utc>)>>;
}

#[cfg(test)]
pub(crate) fn benchmark_phase(name: &'static str) {
    let _ = MEASURE_POSTS.try_with(|times| times.lock().unwrap().push((name, chrono::Utc::now())));
}

pub(super) async fn attempt(
    ctx: &Ctx,
    r: &Ready,
    txs: &[Bytes],
    max_block: u64,
    terms: Terms<'_>,
    atomic_payment: bool,
) -> ChannelAttempt {
    let mut started_at = None;
    let began = std::time::Instant::now();
    let result = r
        .send_variant(ctx, txs, max_block, terms, atomic_payment, &mut started_at)
        .await;
    let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
    #[cfg(test)]
    if let Some(t) = started_at {
        let _ = MEASURE_POSTS.try_with(|times| times.lock().unwrap().push((r.ch.id, t)));
    }
    ChannelAttempt {
        id: r.ch.id,
        method: r.method,
        variant_payload: None,
        started_at,
        result,
        ms,
    }
}

/// Отправляет во все выбранные каналы параллельно. Принимает: каналы, подписанную транзакцию, перевод чаевых
/// (только при одном канале), предел блока бандла, условия секвенсора (решение 436: время головы,
/// send/sequencer_cond.rs head_time; решение 438: knownAccounts пулов маршрута; Terms::default() — без условия: отмена,
/// каналы без окна). Возвращает: кто принял и кто не ответил ясно.
/// Ошибки: ChannelRejected — все каналы ответили отказом и свой узел не знает ни транзакцию, ни перевод чаевых
/// (решение 154, send/absent.rs: транзакции точно нигде нет; причины всех каналов в тексте).
pub async fn dispatch(
    ctx: &Ctx,
    stats: &Stats,
    ready: &[Ready],
    tx: &Bytes,
    tip_tx: Option<&Bytes>,
    max_block: u64,
    terms: Terms<'_>,
) -> GatewayResult<Dispatched> {
    // Ревью 438 (E): условие пулов при нескольких каналах — журнал с причиной.
    sequencer_cond::warn_multi(ctx, ready, terms);
    // Решение 497 (К-4): несколько каналов, без условия пулов — возврат после первого «принят», остальные полосы
    // дописываются фоном (send/dispatch_early.rs).
    // Замер задержки отправки в тестах (MEASURE_POSTS, task-local) снимает все полосы в одной задаче — в нём прежний путь.
    #[cfg(test)]
    let measuring = MEASURE_POSTS.try_with(|_| ()).is_ok();
    #[cfg(not(test))]
    let measuring = false;
    if ready.len() > 1 && terms.known.is_none() && !measuring {
        return dispatch_early::run(ctx, stats, ready, tx, tip_tx, max_block, terms.head_time)
            .await;
    }
    let jobs = ready.iter().map(|r| {
        let mut txs = vec![tx.clone()];
        if let (SendMethod::Bundle, Some(t)) = (r.method, tip_tx) {
            txs.push(t.clone());
        }
        async move { attempt(ctx, r, &txs, max_block, terms, false).await }
    });
    let mut all = vec![tx.clone()];
    all.extend(tip_tx.cloned());
    classify(ctx, stats, join_all(jobs).await, &all, max_block, true).await
}

/// Решение 496: итог повторной подачи уже подписанной транзакции по одному каналу: (канал, мс ответа, отказ — None,
/// если канал принял).
pub type Lane = (String, u64, Option<String>);

/// Что делает: повторная подача уже подписанной транзакции (той же отмены, тот же хеш) во все каналы параллельно —
/// без разбора classify: не пишет send.channel_rejected на каждый отказ, не трогает счётчики и состояние каналов и не
/// спрашивает узел (каналы уже получали эту транзакцию; «already known» — успех, send/ready.rs). Принимает: окружение,
/// каналы исходной транзакции, байты, предел блока бандла. Возвращает: итог по каждому каналу. Ошибок нет.
pub async fn resubmit(ctx: &Ctx, ready: &[Ready], tx: &Bytes, max_block: u64) -> Vec<Lane> {
    let txs = [tx.clone()];
    let jobs = ready
        .iter()
        .map(|r| attempt(ctx, r, &txs, max_block, Terms::default(), false));
    join_all(jobs)
        .await
        .into_iter()
        .map(|a| (a.id.to_string(), a.ms, a.result.err().map(|e| e.message)))
        .collect()
}

/// Publishes each channel's selected variant as soon as that channel is ready.
/// All variants spend one nonce. Preparation includes durable registration
/// before returning a paid payload; a local failure selects the signed bare swap.
pub async fn dispatch_variants<'a, T, F, P>(
    ctx: &Ctx,
    stats: &Stats,
    ready: &'a [Ready],
    base: &Bytes,
    max_block: u64,
    terms: Terms<'_>,
    prepare: P,
) -> GatewayResult<(Dispatched, Vec<T>)>
where
    F: std::future::Future<Output = GatewayResult<Option<(Bytes, T)>>> + Send,
    P: Fn(&'a Ready) -> F + Sync,
    T: Send,
{
    sequencer_cond::warn_multi(ctx, ready, terms);
    let jobs = ready.iter().map(|channel| {
        let prepared = prepare(channel);
        async move {
            let (payload, evidence) = match prepared.await? {
                Some((bytes, proof)) => (bytes, Some(proof)),
                None => (base.clone(), None),
            };
            let mut result = attempt(
                ctx,
                channel,
                std::slice::from_ref(&payload),
                max_block,
                terms,
                evidence.is_some(),
            )
            .await;
            result.variant_payload = Some(payload);
            Ok((result, evidence))
        }
    });
    let mut attempts = Vec::with_capacity(ready.len());
    let mut evidence = Vec::new();
    let mut submitted = Vec::new();
    let mut skipped = None;
    for lane in join_all(jobs).await {
        let (result, proof) = match lane {
            Ok(result) => result,
            Err(error) => {
                skipped = Some(error);
                continue;
            }
        };

        if result.started_at.is_some()
            && let Some(proof) = proof
        {
            evidence.push(proof);
        }
        if let Some(raw) = &result.variant_payload
            && !submitted.contains(raw)
        {
            submitted.push(raw.clone());
        }
        attempts.push(result);
    }
    if attempts.is_empty()
        && let Some(error) = skipped.take()
    {
        return Err(error);
    }
    // If any lane lost its nonce claim, a rejected sibling cannot release that claim.
    let classified = classify(ctx, stats, attempts, &submitted, max_block, true)
        .await
        .map_err(|error| skipped.unwrap_or(error))?;
    Ok((classified, evidence))
}

/// Отправляет весь бандл из нескольких транзакций (решение 84) во все выбранные каналы параллельно. Все каналы должны
/// быть способны на бандл (channel.method = bundle): одиночный канал взял бы только первую транзакцию и потерял
/// остальные. Транзакции идут как есть, по порядку (nonce уже проставлен), revertingTxHashes пуст (всё-или-ничего —
/// eth_sendBundle без разрешения на откат). Принимает: каналы, подписанные транзакции бандла по порядку, предел блока.
/// Возвращает: кто принял и кто не ответил ясно. Ошибки: NotConfigured (есть не-бандл канал), ChannelRejected (никто).
/// Решение 299: при send.bundle_skip_single = да одиночные каналы исключает заранее вызывающий (send/bundle_pick.rs
/// pick) — сюда они не доходят; проверка ниже остаётся защитой. Решение 436: без условия секвенсора (у секвенсора
/// бандла нет).
pub async fn dispatch_slice(
    ctx: &Ctx,
    stats: &Stats,
    ready: &[Ready],
    txs: &[Bytes],
    max_block: u64,
) -> GatewayResult<Dispatched> {
    if let Some(r) = ready.iter().find(|r| r.method != SendMethod::Bundle) {
        return Err(ctx.err(
            ErrorCode::NotConfigured,
            format!(
                "Канал {} не в режиме бандла (channel.method): мульти-tx бандл через него не отправить",
                r.ch.title
            ),
        ));
    }
    // Аудит 3B B1: несколько каналов — возврат после первого «принят» (К-4, send/dispatch_early.rs slice).
    #[cfg(test)]
    let measuring = MEASURE_POSTS.try_with(|_| ()).is_ok();
    #[cfg(not(test))]
    let measuring = false;
    if ready.len() > 1 && !measuring {
        return dispatch_early::slice(ctx, stats, ready, txs, max_block).await;
    }
    let jobs = ready
        .iter()
        .map(|r| attempt(ctx, r, txs, max_block, Terms::default(), false));
    classify(ctx, stats, join_all(jobs).await, txs, max_block, true).await
}

/// Разбор итогов отправки по каналам: счётчики, журнал, кто принял и кто не ответил ясно. Принимает: итоги каналов
/// (id, способ, итог), отправленные транзакции (для проверки решения 154 и хеша в журнале), предел блока бандла (для
/// журнала). Ошибки: ChannelRejected — ни один канал не принял и свой узел не знает ни одной из транзакций
/// (транзакции точно нигде нет; причины всех каналов в тексте).
pub(super) async fn classify(
    ctx: &Ctx,
    stats: &Stats,
    results: Vec<ChannelAttempt>,
    txs: &[Bytes],
    max_block: u64,
    check_absent: bool,
) -> GatewayResult<Dispatched> {
    // Площадки могли ждать chainId после подписания. Ни один POST не начинался:
    // отказ локального допуска окончателен. После начала хотя бы одного POST действуют штатные правила сверки.
    if results.iter().all(|r| r.started_at.is_none())
        && (crate::gateway::cycle_guard::active() || super::exec::txs::root_transport_active())
        && let Some(e) = results.iter().find_map(|r| r.result.as_ref().err())
    {
        return Err(e.clone());
    }
    let mut out = Dispatched::default();
    let mut why = Vec::new();
    let ids: Vec<String> = results.iter().map(|a| a.id.to_string()).collect();
    // Один канал мог принять ту же транзакцию. Время его запроса добавляем лишь
    // к первому отказу; полностью успешная отправка не создаёт новых записей.
    let mut accepted_times = String::new();
    if results.iter().any(|a| a.result.is_err()) {
        for a in results.iter().filter(|a| a.result.is_ok()) {
            if let Some(start) = a.started_at {
                use std::fmt::Write;
                let _ = write!(
                    accepted_times,
                    "; принят {}, HTTP старт {}",
                    a.id,
                    start.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
                );
            }
        }
    }
    for ChannelAttempt {
        id,
        method,
        started_at,
        variant_payload,
        result,
        ms,
    } in results
    {
        out.ms.push((id.to_string(), ms));
        match result {
            Ok(()) => {
                // К-5: любое «принят» обнуляет счёт отказов правилами подряд.
                stats.update(id, |s| {
                    s.sent += 1;
                    s.rule_rejects_row = 0;
                });
                out.accepted.push(id.to_string());
            }
            // spec-K К-7: «уже есть в канале» — не отказ (для решения 154 — как неясный ответ), счётчик отказов не растёт.
            Err(e) if reject_kind::already_in_channel(&e.message) => {
                let msg = format!("{id}: транзакция уже есть в канале — {}", e.message);
                ctx.log(Level::Info, "send.channel_already", msg, None)
                    .await;
                out.uncertain.push(id.to_string());
            }
            Err(e) => {
                // К-5 (решение 497): отказ по правилам билдера (nonce, предел блока, прибыль, откат симуляции, размер,
                // мемпул — send/reject_kind.rs) канал не ломает, но виден счётом подряд и последним текстом;
                // Failing — только сбой транспорта, HTTP или формата.
                let rule = matches!(
                    reject_kind::kind(&e.message),
                    reject_kind::RejectKind::Rule(_)
                );
                stats.update(id, |s| {
                    s.rejected += 1;
                    if rule {
                        s.rule_rejects_row += 1;
                        s.last_rule_reject = Some(e.message.clone());
                    } else {
                        s.state = crate::core::types::ChannelState::Failing {
                            reason: e.message.clone(),
                        };
                    }
                });
                // Решение 303, дополнение: данные ошибки канала, Permit2, хеш и предел блока — для разбора (reject_log.rs).
                ctx.log(
                    Level::Warn,
                    "send.channel_rejected",
                    format!(
                        "{}; HTTP: {}{}",
                        reject_log::line(
                            ctx,
                            id,
                            &e,
                            variant_payload.as_ref().map_or(txs, std::slice::from_ref),
                            method,
                            max_block
                        ),
                        started_at.map_or_else(
                            || "не начат".to_owned(),
                            |t| format!(
                                "старт {}",
                                t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
                            )
                        ),
                        std::mem::take(&mut accepted_times)
                    ),
                    None,
                )
                .await;
                // Нет ясного ответа — запрос мог дойти до канала: транзакция считается отправленной.
                if matches!(
                    e.code,
                    ErrorCode::Timeout | ErrorCode::Unreachable | ErrorCode::BadResponse
                ) {
                    out.uncertain.push(id.to_string());
                }
                why.push(format!("{id}: {}", e.message));
            }
        }
    }
    // Решение 497 (К-4): поздняя полоса канала после первого «принят» — только счётчики и журнал, без проверки
    // решения 154 (транзакция уже принята другим каналом).
    if check_absent && out.accepted.is_empty() && out.uncertain.is_empty() {
        let ms = std::mem::take(&mut out.ms);
        return absent::rejected_all(ctx, ids, why, txs)
            .await
            .map(|d| Dispatched { ms, ..d });
    }
    Ok(out)
}

/// Чаевые, которые будут заплачены при текущих настройках каналов (для расчёта затрат, решение 35):
/// только если готов ровно один канал, бандлом и с включёнными чаевыми. Возвращает: сумму в wei. Ошибок нет.
pub fn planned_tip(ctx: &Ctx) -> Option<U256> {
    let ready: Vec<Ready> = channels::of(ctx)
        .filter_map(|c| ready::prepare(ctx, c).ok())
        .collect();
    tip(&ready).map(|(_, amount)| amount)
}

/// Умеют ли бандл ВСЕ каналы, готовые сейчас (решение 121 B3) — так же, как потребует отправка бандла
/// (dispatch_slice: любой не-бандловый канал → NotConfigured). Нужна на котировке: маршрут бандлом при таких каналах
/// неисполним (сигнал есть, сделки нет). Решение 299: send.bundle_skip_single = да — достаточно хотя бы одного
/// бандлового канала (одиночные исключаются из отправки бандла, send/bundle_pick.rs). Возвращает: Ok или понятную
/// причину. Ошибок нет.
pub fn planned_bundle_ok(ctx: &Ctx) -> Result<(), String> {
    let ready: Vec<Ready> = channels::of(ctx)
        .filter_map(|c| ready::prepare(ctx, c).ok())
        .collect();
    if ready.is_empty() {
        return Err("нет ни одного готового канала отправки — бандл некуда отправить".into());
    }
    if bundle_pick::enabled(ctx) {
        return bundle_pick::planned(&ready);
    }
    let single: Vec<&str> = ready
        .iter()
        .filter(|r| r.method != SendMethod::Bundle)
        .map(|r| r.ch.title)
        .collect();
    if single.is_empty() {
        return Ok(());
    }
    Err(format!(
        "маршрут исполняется только бандлом, а включённые каналы отправки {} не в режиме бандла (channel.method) — \
         сигнал, авто-сделкой не исполняется; оставьте включёнными только бандловые каналы или включите \
         send.bundle_skip_single (одиночные исключаются из отправки бандла, решение 299)",
        single.join(", ")
    ))
}

/// Что делает: spec-K К-1 на котировке — бандл не меньше чем из `n` транзакций (свопы маршрута; approve добавятся
/// только при нехватке разрешения — здесь нижняя граница) примет хотя бы один готовый бандловый канал по тому же
/// правилу channel.bundle_max_txs, что отправка (bundle_pick::fit). Принимает: окружение, число транзакций.
/// Возвращает: Ok или причина. Ошибок нет.
pub fn planned_bundle_fits(ctx: &Ctx, n: usize) -> Result<(), String> {
    planned_bundle_ok(ctx)?;
    let ready: Vec<Ready> = channels::of(ctx)
        .filter_map(|c| ready::prepare(ctx, c).ok())
        .filter(|r| r.method == SendMethod::Bundle)
        .collect();
    bundle_pick::fit(ctx, ready, n)
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Нижняя граница цены газа по каналам, готовым сейчас (для расчёта затрат: газ в котировке не ниже того, с которым
/// транзакция реально уйдёт). Ошибки: NotConfigured — нет ни одного готового канала.
pub fn planned_floor(ctx: &Ctx) -> GatewayResult<U256> {
    let ready: Vec<Ready> = channels::of(ctx)
        .filter_map(|c| ready::prepare(ctx, c).ok())
        .collect();
    if ready.is_empty() {
        return Err(ctx.err(
            ErrorCode::NotConfigured,
            "Нет ни одного готового канала отправки — газ сделки не считается",
        ));
    }
    Ok(gas_floor(&ready))
}
