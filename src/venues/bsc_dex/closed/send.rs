//! Файл: venues/bsc_dex/closed/send.rs
//! Что делает: решение 627 — одна транзакция закрытым путём от начала до итога. Шаги те же и в том же порядке, что у
//! exec/txs.rs send_with_gas: настройки отправки, сверка сети, цена газа и предел пары, nonce, лимит газа, подписант, подпись,
//! запас нативной монеты, резерв цикла, строка попыток, отправка, слежение отдельной задачей с удержанием очереди. Отличия:
//! вместо каналов — строители (closed/bundle.rs), целевые блоки — от головы, прочитанной после подписи; отмена не
//! подписывается и не шлётся никогда; слежение — closed/track.rs. Чаевые — нижние (по режиму send.tip_mode) и сверх них доля
//! прибыли (closed/price.rs), если задана; у продажи — send.sell_tip_gwei (closed/sale.rs tip).
//! Решение 670: продажа и подписанная котировка — тем же путём. У котировки до первого запроса — своя бронь (closed/reserve.rs), газ
//! Tokenlon — из замера личного узла. Продажа целится в send.sell_target_blocks блоков, и невход её виден на голове последнего из них;
//! до подписи — не вошла ли прежняя её попытка (closed/sale.rs earlier; nonce прежний — запросов нет).
//! Решение 735: слот следующего блока уже начался — целевых блоков больше (closed/slot.rs).
//! Решение 730: разрешение (approve) — тем же путём, без запроса сделки (req — None): как продажа, но без разбора монеты.
//! Кто вызывает: closed/path.rs submit, closed/cycle.rs send, closed/signed.rs send, closed/approval.rs send.
//! От чего зависит: closed/{bundle, track, after, reserve, sale, slot}.rs, exec/{txs, tx_fee, gas_fund, restart_row, chain_tx, swap_ctx}.rs,
//! send/{tx, settle, sent_log}.rs, wallet/{nonce, signer}.rs, node/chain_seen.rs, gateway/{cycle_guard, urgency}.rs.
//! Настройки: send.* через send/tx.rs (SendCfg — до отправки); send.bundle_max_blocks — сколько блоков подряд (у продажи —
//! send.sell_target_blocks), send.sell_tip_gwei.

use alloy_primitives::{Address, Bytes, TxKind, U256};

use crate::core::types::{SendMethod, TradeRequest, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::{cycle_guard, urgency};

use super::super::exec::txs::{Done, Env, before_post};
use super::super::exec::{chain_tx, gas_fund, restart_row, swap_ctx, tip_gate, tx_fee};
use super::super::node::chain_seen;
use super::super::send::settle::{self, After};
use super::super::send::track::Tracked;
use super::super::send::track_util::Follow;
use super::super::send::{sent_log, tx};
use super::super::wallet::closed_row::{self, Miss};
use super::super::wallet::nonce::Slot;
use super::super::wallet::{inflows::SwapGuard, signer};
use super::path::{Closed, Purpose, stopped};
use super::price::Tip;
use super::super::tokenlon::private_node::Measurement;
use super::{after, bundle, reserve, sale, slot as slot_clock, track};
use crate::core::coin_key::scope_id;

/// Плата за транзакцию: чаевые сверх нижних (покупка), готовые чаевые за газ (круг), газ по замеру личного узла (Tokenlon).
#[derive(Default)]
pub(super) struct Fees<'a> {
    pub extra: Option<Tip>,
    pub own: Option<u128>,
    pub measured: Option<&'a Measurement>,
}

/// Отказ разрешению: отправлять некому.
pub(super) const NO_APPROVAL: &str = "разрешение (approve) в Ethereum уходит только строителям блоков, а готового нет — не отправлено. Экран \
                                      «Каналы отправки»: включить строителя, задать channel.url";

/// Отправляет обмен строителям и ждёт итога. Принимает: окружение, место в очереди, путь, (адрес, данные, сумма), отметку
/// «идёт обмен» (держится до итога), предел цены газа пары, плату, запрос (None — разрешение). Возвращает: Done; «не вошла» — без отмены, nonce свободен (и
/// когда ясно отказали все строители).
/// Ошибки: до отправки — настройки, узел, откат оценки газа, NoRoute (цена газа выше предела пары), InsufficientBalance;
/// OutcomeUnknown — исход не установлен, очередь остановлена.
pub(super) async fn send(
    env: &Env,
    slot: &Slot,
    path: &Closed,
    (to, data, value): (Address, Bytes, U256),
    (keep, cap): (Option<SwapGuard>, Option<U256>),
    Fees { extra, own, measured }: Fees<'_>,
    req: Option<&TradeRequest>,
) -> GatewayResult<Done> {
    let ctx = &env.ctx;
    let cfg = tx::SendCfg::read(ctx)?;
    let chain_id = chain_seen::ensure(ctx).await?;
    let blocks = sale::blocks(ctx, path.purpose, cfg.bundle_max);
    let price = tx_fee::price(env, &[], own).await?;
    if let Some(c) = cap.filter(|c| price.cap() > *c) {
        let why = format!("цена газа транзакции {price} wei выше предела пары maxGasPrice {c} wei — своп не отправлен");
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    let from = slot.from;
    let nonce = slot.nonce(ctx).await?;
    if let Some(req) = req {
        sale::earlier(ctx, req, nonce).await?;
    }
    let (est, gas) = match measured {
        Some(m) => {
            let limit = m.gas_limit(ctx, chain_id, from, (TxKind::Call(to), &data, value), price.cap())?;
            (limit, limit)
        }
        None => {
            let est = tx::estimate(ctx, from, to, &data, value).await?;
            (est.to(), tx::with_margin(ctx, est, ctx.dec("send.gas_limit_margin_pct")?)?)
        }
    };
    // Чаевые от прибыли: сумма делится на оценку газа без запаса (решение 643), база — та же, новых запросов нет.
    let more = if path.purpose == Purpose::Sell { sale::tip(env) } else { extra.and_then(|t| t.over(ctx, est)) };
    let price = after::raised(ctx, price, more, cap)?;
    // Решение 628: предел чаевых пула — по цене, которая будет подписана.
    tip_gate::swap(ctx, &price)?;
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
    let lanes: Vec<_> = path.lanes.iter().filter(|l| l.builder.lane_for(ctx, path.purpose).is_ok()).cloned().collect();
    if lanes.is_empty() {
        return Err(match (path.purpose, req) {
            (Purpose::Cycle, _) => ctx.err(ErrorCode::NotConfigured, "Все строители выключились, пока собирался круг, — не отправлено"),
            (_, Some(req)) => stopped(ctx, req),
            (_, None) => ctx.err(ErrorCode::NotApplicable, NO_APPROVAL),
        });
    }
    // Голова — после подписи и запросов: цель считается от самой новой.
    let head = env.heads.fresh(ctx)?.number;
    // Решение 735: слот «головы + 1» уже начался — его блок собран, добавляем следующие.
    let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default();
    let (first, last) = (head + 1, head + blocks + slot_clock::passed(chain_id, head, env.heads.block_time(), now));
    restart_row::write(ctx, &queue_key, nonce, signed.hash, head);
    closed_row::target(ctx, &queue_key, (nonce, signed.hash), last);
    before_post(ctx)?;
    let fee_only = gas_fund::need_wei(U256::ZERO, price.cap(), gas, None);
    let signed_quote = reserve::take(ctx, slot, (nonce, signed.hash), (need, fee_only)).await?;
    let (hash, hold, follow) = (signed.hash, slot.hold(), Follow { sent_block: head, ..Follow::default() });
    let after = After { ctx, heads: &env.heads, stats: &env.stats, cfg: &cfg, from, nonce, hash, follow: Some(&follow) };
    // «Занята» — до первого запроса: пока строители отвечают, продажи этого кошелька ждут очереди, а не получают отказ.
    // Прервали посреди отправки — страж останавливает очередь: бандл мог дойти.
    settle::busy(&after, &hold).await;
    let mut unwatched = after::Unwatched { hold: hold.clone(), nonce, hash, armed: true };
    let sent = bundle::dispatch(ctx, &env.stats, &lanes, &key, &signed.raw, (first, last)).await;
    if !matches!(&sent, Ok(d) if !d.all().is_empty()) {
        // Ни один запрос не ушёл или ясно отказали все: транзакции нет нигде, nonce свободен.
        unwatched.armed = false;
        settle::settle(&after, &hold, &Tracked::bare(TxOutcome::NotIncluded, None)).await;
        if signed_quote {
            reserve::close(ctx, hash, "Строители отказали: подпись не принята никем").await;
        }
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
    let (task_env, task_follow, hold_out) = (env.clone(), follow.clone(), hold.clone());
    let (purpose, sell) = (path.purpose, path.purpose == Purpose::Sell);
    let miss = req.map(|req| {
        // Круг монету не покупает: стоп и пауза монеты — не о нём.
        let coin = (purpose == Purpose::Buy).then_some(&req.asset);
        let id = coin.map(scope_id).unwrap_or_default();
        let ticker = if purpose == Purpose::Cycle { String::new() } else { req.asset.ticker.clone() };
        let ask = sale::ask(req, (hash, nonce), &channels);
        Miss { hash, nonce, last, deal: req.deal_id.clone(), coin: id, ticker, sell, ask }
    });
    env.allow.clear();
    let watch = track::Watch { env: env.clone(), cfg, hash, nonce, from, blocks: (first, last), channels: channels.clone(), fast: sell };
    unwatched.armed = false;
    let job = tokio::spawn(urgency::scope(urgency::current(), async move {
        let e = &task_env;
        let a = After { ctx: &e.ctx, heads: &e.heads, stats: &e.stats, cfg: &cfg, from, nonce, hash, follow: Some(&task_follow) };
        settle::guarded(&a, &hold, async {
            let t = track::resolve(&watch).await;
            drop(keep);
            settle::settle(&a, &hold, &t).await;
            after::outcome(e, &hold, (hash, miss), purpose, &t).await;
            t
        })
        .await
    }));
    let joined = settle::joined(&after, &hold_out, job).await;
    env.allow.clear();
    let t = joined.unwrap_or_else(|why| Tracked::bare(TxOutcome::Pending, Some(why)));
    let mut chain = chain_tx::chain_tx(hash, nonce, channels, SendMethod::Bundle, &t, None);
    // Своих отмен нет: nonce заняла прежняя транзакция — её газ платит прежняя сделка.
    chain.cancel_gas_bnb = None;
    if let Some(why) = &t.unresolved {
        let text = format!("Исход транзакции {hash} неизвестен ({why}) — очередь кошелька остановлена до ручной проверки");
        let seed = swap_ctx::with_cancels(swap_ctx::seed(&chain, None), &[]);
        return Err(ctx.err(ErrorCode::OutcomeUnknown, text).with_tx(chain).pending(seed));
    }
    if signed_quote && t.outcome == TxOutcome::NotIncluded && t.cancel.is_none() {
        reserve::close(ctx, hash, "Бандл не вошёл в целевые блоки").await;
    }
    Ok(Done { chain, receipt: t.receipt, cancel: t.cancel, tip_bnb: None, cancels: Vec::new() })
}
