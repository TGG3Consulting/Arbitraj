//! Файл: venues/bsc_dex/resolve_single.rs
//! Что делает: позднее выяснение своим узлом ОДИНОЧНОЙ транзакции кошелька с неизвестным исходом (своп, разрешение,
//! цикл DEX ↔ DEX через исполнитель), когда в «чем найти» известны хеши отправленных трекером отмен (exec/swap_ctx.rs
//! cancels; ветка t42/small-fixes, дополнение решений 231 и 233 п. 4: «место могла занять отмена с газом, а её хеша в
//! "чем найти" нет»). Порядок чтения — как у бандла (resolve_bundle.rs): сначала голова и nonce кошелька на блоке
//! «голова − send.replaced_confirm_blocks», ПОТОМ квитанции исходной и всех отмен (eth_getTransactionReceipt), а если
//! квитанций нет — знает ли узел их в блоке (eth_getTransactionByHash). Вердикт — exec/single_rebuild.rs judge:
//! - исходная в блоке — итог как раньше (resolve.rs landed → exec/swap_rebuild.rs);
//! - отмена в блоке — «не исполнено»: TxNotIncluded с фактом транзакции (cancel_hash, cancel_gas_bnb — газ отмены в
//!   затраты), как обычный путь (exec/result.rs); ядро принимает его как окончательный итог (core/outcome_resolve.rs
//!   definitive: отмена в блоке), продажа — безопасный повтор (решение 229 cancel_confirmed), цикл — Closed, газ в затраты;
//! - противоречие (nonce занят ни нашей транзакцией, ни отменой; или обе в блоке) — NotApplicable, человек;
//! - ждём — None, ядро спросит ещё.
//!
//! Очередь кошелька, остановленная этой транзакцией (тот же хеш и nonce), снимается при выясненном исходе (resolve.rs
//! release_if_ours: nonce должен быть занят).
//! Вывод из кошелька DEX (ветка t49/withdraw-cancel) — тот же вердикт (verdict), итог вывода — resolve_withdraw.rs.
//! Кто вызывает: resolve.rs (trade — у контекста есть cancels); через него resolve_cycle.rs; resolve_withdraw.rs (verdict).
//! От чего зависит: exec/{single_rebuild, swap_ctx}.rs, node/{rpc, heads}.rs, send/receipt.rs, wallet/signer.rs (адрес
//! кошелька, если в контексте его нет — разрешение), parts.rs, resolve.rs (landed, release_if_ours).
//! Настройки: send.replaced_confirm_blocks, feed.stale_after_ms (свежая голова).
//!
//! eth_getTransactionCount(address, block) — execution-apis 16caee27 src/eth/state.yaml; квитанция —
//! src/eth/transaction.yaml#L127-L165 (null, пока нет в блоке); eth_getTransactionByHash — src/eth/transaction.yaml.

use alloy_primitives::{B256, U64};
use serde_json::json;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::exec::single_rebuild::{self, Seen, Verdict};
use super::exec::swap_ctx::SwapCtx;
use super::node::rpc;
use super::parts::Parts;
use super::send::receipt::{self, Receipt};
use super::wallet::signer;

/// Что делает: исход одиночной транзакции с известными отменами (см. шапку). Принимает: части адаптера, исходный
/// запрос, «чем найти», его контекст (cancels = Some), (хеш, nonce из «чем найти»). Возвращает: Some(итог) — исходная
/// в блоке; None — исход пока не установлен. Ошибки: TxNotIncluded — nonce занят нашей отменой в блоке (окончательно,
/// с фактом транзакции и газом отмены); NotApplicable — противоречие или нет nonce (человек); как у resolve.rs landed;
/// узел, StaleData, NotConfigured, ключ (ядро спросит ещё).
pub async fn trade(
    p: &Parts,
    req: TradeRequest,
    pend: &PendingRef,
    c: &SwapCtx,
    (hash, nonce): (B256, Option<u64>),
) -> GatewayResult<Option<TradeResult>> {
    let ctx = &p.ctx;
    let (n, v) = verdict(p, c, (hash, nonce)).await?;
    match v {
        Verdict::Wait(_) => Ok(None),
        Verdict::Ours(r) => super::resolve::landed(p, req, pend, (hash, Some(n)), r)
            .await
            .map(Some),
        Verdict::Cancelled(h, r) => {
            if let Some(call) = c.module_order() {
                if c.chain
                    .as_ref()
                    .is_some_and(|v| v.hash != hash || v.nonce != n)
                {
                    return Err(ctx.err(
                        ErrorCode::OutcomeUnknown,
                        "Подписанное поручение модуля расходится с сохранённым nonce",
                    ));
                }
                call.cancelled(ctx, hash, h, n, &r).await?;
            }
            if let Some(proof) = c.registered_v3.as_deref().filter(|p| p.market.maverick) {
                if c.chain
                    .as_ref()
                    .is_some_and(|v| v.hash != hash || v.nonce != n)
                {
                    return Err(ctx.err(
                        ErrorCode::OutcomeUnknown,
                        "Maverick V2: исходные nonce и хеш изменились",
                    ));
                }
                super::exec::maverick_two_wire::cancelled(ctx, proof, hash, h, n, &r).await?;
            }
            let queue = super::resolve::release_if_ours(p, hash, Some(n), false).await;
            // Решение 497 (Q1): nonce занят не отменой ЭТОЙ транзакции (прежней операцией или её отменой) — газ той
            // квитанции в факт этой сделки не идёт (его платит прежняя сделка).
            let own = c.cancels.as_ref().is_some_and(|l| l.contains(&h));
            let out = single_rebuild::cancelled(ctx, c, hash, (h, r), &queue, own);
            super::resolve::tip_gas(p, c, out).await.map(Some)
        }
        Verdict::Odd(why) => {
            if c.module_order().is_some()
                || c.registered_v3
                    .as_deref()
                    .is_some_and(|p| p.market.maverick)
            {
                return Err(ctx.err(
                    ErrorCode::OutcomeUnknown,
                    format!("Конфликт исхода подписанного обмена {hash}: {why}"),
                ));
            }
            // Решение 497 (W2): nonce занят транзакцией не из наших хешей — найти её в блоке (wallet/nonce_find.rs);
            // пустая отмена кошелька (перевод себе без данных) — «не исполнено», как наша отмена.
            let wallet = match c.wallet {
                Some(w) => w,
                None => signer::address(ctx)?,
            };
            let head = p.heads.fresh(ctx)?.number;
            let row = super::wallet::queue_store::cancels_load(ctx)
                .await
                .ok()
                .flatten();
            let first = row.filter(|r| r.nonce == n).and_then(|r| r.first_block);
            if let Some((_, tx)) =
                super::wallet::nonce_find::find(ctx, wallet, n, (head, first)).await?
                && super::wallet::nonce_find::kind(&tx)
                    == super::wallet::nonce_find::Kind::EmptyCancel
                && let Some(r) = receipt::read(ctx, tx.hash).await?
            {
                let queue = super::resolve::release_if_ours(p, hash, Some(n), false).await;
                let out = single_rebuild::cancelled(ctx, c, hash, (tx.hash, r), &queue, true);
                return super::resolve::tip_gas(p, c, out).await.map(Some);
            }
            let queue = super::resolve::release_if_ours(p, hash, Some(n), false).await;
            Err(ctx.err(
                ErrorCode::NotApplicable,
                format!("транзакция {hash}: {why}; {queue}; исход проверяет человек"),
            ))
        }
    }
}

/// Что делает: читает своим узлом то, что нужно вердикту (см. шапку: голова и nonce кошелька на блоке «голова −
/// send.replaced_confirm_blocks», затем квитанции исходной и отмен, затем — знает ли узел их в блоке), и выносит
/// вердикт exec/single_rebuild.rs judge. Общая часть свопа / цикла (trade) и вывода (resolve_withdraw.rs).
/// Принимает: части адаптера, контекст «чем найти» (cancels = Some), (хеш, nonce из «чем найти»).
/// Возвращает: (nonce транзакции, вердикт). Ошибки: NotApplicable — нет nonce (человек); узел, StaleData, NotConfigured,
/// ключ (ядро спросит ещё).
pub(super) async fn verdict(
    p: &Parts,
    c: &SwapCtx,
    (hash, nonce): (B256, Option<u64>),
) -> GatewayResult<(u64, Verdict)> {
    let ctx = &p.ctx;
    let mut cancels = c.cancels.clone().unwrap_or_default();
    let Some(n) = nonce.or(c.chain.as_ref().map(|t| t.nonce)) else {
        return Err(ctx.err(
            ErrorCode::NotApplicable,
            format!("в «чем найти» транзакции {hash} нет nonce — исход проверяет человек"),
        ));
    };
    let wallet = match c.wallet {
        Some(w) => w,
        None => signer::address(ctx)?,
    };
    // Решение 497 (Q1): к отменам из «чем найти» — все наши хеши этого nonce из строки попыток (прежние операции и их
    // отмены, замещения), кроме самой транзакции: квитанция любого = «не исполнена, nonce занят нашей транзакцией».
    let row = super::wallet::queue_store::cancels_load(ctx)
        .await
        .ok()
        .flatten();
    // Решение 497 (R1, шаг 11): замещения этого nonce — не «отмены»: вошедшее замещение — исполненный своп. Замещение —
    // тот же своп той же исходной (меняются только amountOutMin и цена газа, exec/replace.rs): контекст разбора — «чем
    // найти» исходной (subs_ctx = контекст строки, чья исходная = этот хеш). Замещения чужой исходной — человек.
    let subs: Vec<B256> = row
        .as_ref()
        .filter(|r| r.nonce == n)
        .map(|r| r.subs.clone())
        .unwrap_or_default();
    let own_subs = row.as_ref().is_some_and(|r| r.nonce == n && r.hash == hash);
    for h in super::wallet::queue_store::Cancels::ours(row.as_ref(), n) {
        if h != hash && !cancels.contains(&h) && !subs.contains(&h) {
            cancels.push(h);
        }
    }
    if !subs.is_empty()
        && let Some((_, r)) = receipt::find(ctx, &subs).await?
    {
        if own_subs {
            return Ok((n, Verdict::Ours(r)));
        }
        return Ok((
            n,
            Verdict::Odd(format!(
                "nonce {n} занят замещением другой исходной транзакции — исход проверяет человек"
            )),
        ));
    }
    let confirm = ctx.int("send.replaced_confirm_blocks")?;
    let head = p.heads.fresh(ctx)?.number;
    let deep_tag = format!("{:#x}", head.saturating_sub(confirm));
    let deep: U64 = rpc::call(ctx, "eth_getTransactionCount", json!([wallet, deep_tag])).await?;
    let ours: Option<Receipt> = receipt::read(ctx, hash).await?;
    let cancel = match ours {
        Some(_) => None,
        None => receipt::find(ctx, &cancels)
            .await?
            .map(|(i, r)| (cancels[i], r)),
    };
    let mut all = vec![hash];
    all.extend_from_slice(&cancels);
    let in_block = ours.is_none() && cancel.is_none() && receipt::in_block(ctx, &all).await?;
    let seen = Seen {
        ours,
        cancel,
        in_block,
        nonce: n,
        nonce_deep: deep.to(),
        head,
        confirm,
    };
    Ok((n, single_rebuild::judge(seen, cancels.len())))
}
