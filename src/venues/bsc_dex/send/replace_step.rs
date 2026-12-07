//! Файл: venues/bsc_dex/send/replace_step.rs
//! Что делает: решение 497 (R1, spec-Q-v12 §2.1.2–2.1.4; ответы интегратора 05.12) — замещение продажи выхода на сроке
//! трекера: сборка тем же путём (Watch.replace — exec/replace.rs), лимит газа — eth_estimateGas на свежей голове с
//! существующей наценкой send.gas_limit_margin_pct (send/tx.rs limit_by; отказ оценки, в том числе откат — цена ушла
//! за границу, — «собрать нельзя»), сверка монеты газа (цена × газ + value), подпись тем же ключом на тот же nonce по
//! цене ступени лестницы; хеш и RLP — в строку попыток nonce (wallet/queue_store.rs subs_add_at, писатель без
//! ожидания) ДО подачи; подача — только в частные каналы сделки (Watch.ready, К-9). Любой отказ — Err с причиной:
//! трекер больше не замещает эту транзакцию и подаёт пустую отмену по той же цене.
//! Кто вызывает: send/track_step.rs (step).
//! От чего зависит: send/track_util.rs (Watch), send/tx.rs (limit_by), send/tx_price.rs, exec/gas_fund.rs,
//! wallet/queue_store.rs, send/mod.rs (dispatch).
//! Настройки: нет своих (send.gas_limit_margin_pct, send.bundle_max_blocks — из SendCfg, прочитаны до отправки).

use alloy_primitives::{TxKind, U256};

use super::super::wallet::signer::SignedTx;
use super::track_util::Watch;
use super::tx_price::TxPrice;

/// Собирает и подписывает замещение по цене `price`, wei. Принимает: что отслеживается, цену. Возвращает: подписанное
/// замещение. Ошибки: Err(причина) — сборщика нет, сборка/оценка газа/монета газа/подпись не удались (→ пустая отмена).
pub async fn sign(w: &Watch, price: U256) -> Result<SignedTx, String> {
    let rb = w.replace.as_ref().ok_or("замещения нет")?;
    let built = rb()
        .await
        .map_err(|e| format!("собрать нельзя: {}", e.message))?;
    let ctx = &w.ctx;
    let gas = super::tx::limit_by(
        ctx,
        w.cfg.gas_margin_pct,
        w.from,
        built.to,
        &built.data,
        built.value,
    )
    .await
    .map_err(|e| format!("оценка газа замещения: {}", e.message))?;
    let need = price
        .saturating_mul(U256::from(gas))
        .saturating_add(built.value);
    super::super::exec::gas_fund::ensure(ctx, w.from, need)
        .await
        .map_err(|e| format!("монета газа замещения: {}", e.message))?;
    // Аудит 3D 2.2: нативная продажа (value > 0) — резерв на газ risk.min_bnb_balance сверх суммы и газа замещения, как
    // у исходной (exec/native.rs reserve_ok).
    if !built.value.is_zero() {
        reserve(w, need).await?;
    }
    TxPrice::Legacy(price)
        .sign(
            ctx,
            &w.key,
            "Подпись замещения",
            w.chain_id,
            w.nonce,
            gas,
            (TxKind::Call(built.to), built.value, built.data),
        )
        .map_err(|e| format!("подпись замещения: {}", e.message))
}

/// Записывает замещение в строку попыток (без ожидания) и подаёт в частные каналы сделки. Принимает: что
/// отслеживается, подписанное замещение, текущий блок. Возвращает: итог по каналам. Ошибки: все каналы отказали и
/// узел транзакцию не знает (как dispatch).
pub async fn post(
    w: &Watch,
    signed: &SignedTx,
    head: u64,
) -> crate::gateway::errors::GatewayResult<super::Dispatched> {
    let ctx = &w.ctx;
    // Ошибка записи не теряется: она идёт в WalletPersist (ворота и тревога, Р16) внутри subs_add_at (аудит М1).
    super::super::wallet::queue_store::subs_add_at(
        ctx,
        &w.queue_key,
        (w.nonce, w.hash, w.sent_block),
        signed.hash,
        signed.raw.clone(),
    );
    let terms = super::sequencer_cond::Terms::default();
    super::dispatch(
        ctx,
        &w.stats,
        &w.ready,
        &signed.raw,
        None,
        head + w.cfg.bundle_max,
        terms,
    )
    .await
}

/// Что делает: резерв монеты газа у нативного замещения: баланс − (value + газ) ≥ risk.min_bnb_balance (как
/// exec/native.rs reserve_ok). Принимает: что отслеживается, трата в wei. Ошибки: Err(причина) → пустая отмена.
async fn reserve(w: &Watch, need: U256) -> Result<(), String> {
    let ctx = &w.ctx;
    let reserve = ctx.dec("risk.min_bnb_balance").map_err(|e| e.message)?;
    let spend = super::super::num::to_decimal(need, super::super::num::BNB_DECIMALS)
        .ok_or_else(|| format!("{need} wei не переводится в монету газа"))?;
    let have = super::super::wallet::balances::bnb(ctx, w.from)
        .await
        .map_err(|e| format!("баланс монеты газа: {}", e.message))?;
    if have - spend < reserve {
        return Err(format!(
            "резерв на газ (risk.min_bnb_balance = {reserve}): нужно {spend}, на кошельке {have}"
        ));
    }
    Ok(())
}
