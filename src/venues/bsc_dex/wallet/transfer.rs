//! Файл: venues/bsc_dex/wallet/transfer.rs
//! Что делает: «вывод» для DEX — перевод монеты из кошелька бота на адрес (депозит биржи) транзакцией ERC-20 transfer
//! через каналы отправки и ожидание итога своим узлом. Стоимость перевода — wallet/transfer_cost.rs, статусы по
//! квитанции — wallet/transfer_status.rs.
//! Нативная монета BNB (решение 62, exec/native.rs): перевод — нативный (value на адрес депозита, без данных), только
//! сверх резерва на газ risk.min_bnb_balance.
//! «Вытеснена» (nonce занят, своей квитанции нет) — OutcomeUnknown с «чем найти» и хешами отправленных отмен
//! (exec/swap_ctx.rs with_cancels): исход выясняет ядро своим узлом (resolve_withdraw.rs; ветка t49/withdraw-cancel).
//! Кто вызывает: mod.rs (контракт withdraw), wallet/transfer_status.rs, wallet/transfer_cost.rs (стоимость перевода).
//! От чего зависит: exec/txs.rs, exec/native.rs, exec/swap_ctx.rs, exec/fill.rs, send/track.rs, tokens.rs, num.rs, wallet/nonce.rs.
//! Настройки: venue.bsc_network [bsc_dex] (какую сеть принимаем в запросе); через вызываемые — send.*, channel.*.
//!
//! transfer(to, value), событие Transfer — https://eips.ethereum.org/EIPS/eip-20 ; квитанция —
//! execution-apis src/eth/transaction.yaml#L127-L165 (research/flow/bsc_send.md, раздел 5).

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U256};
use chrono::Utc;
use rust_decimal::Decimal;

use crate::core::types::{
    Asset, Cost, CostKind, Transfer, TransferStatus, TxOutcome, WithdrawRequest,
};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::unsent::BeforeSend;

use super::super::ctx::Ctx;
use super::super::exec::native;
use super::super::exec::swap_ctx;
use super::super::exec::txs::{self, Env};
use super::super::node::abi::IERC20;
use super::super::num;
use super::super::tokens::Tokens;
use super::nonce::Nonces;
/// Стоимость перевода — в wallet/transfer_cost.rs (контракт withdraw_cost зовёт её отсюда, mod.rs).
pub use super::transfer_cost::cost;

/// Перевод монеты на адрес. Ошибки: адрес, сеть, нет адреса токена, каналы, не попала / откат (с фактом транзакции),
/// OutcomeUnknown — nonce занят без своей квитанции или очередь остановлена (повторять вывод нельзя).
pub async fn withdraw(
    env: &Env,
    tokens: &Tokens,
    nonces: &Nonces,
    req: WithdrawRequest,
) -> GatewayResult<Transfer> {
    let ctx = &env.ctx;
    same_network(ctx, &req.network)?;
    let to: Address = req.address.parse().map_err(|_| {
        ctx.err(
            ErrorCode::InvalidAddress,
            format!(
                "Адрес «{}» — не адрес {}",
                req.address,
                super::super::place_label::network(ctx)
            ),
        )
    })?;
    let token = token(ctx, &req.asset)?;
    let native = native::is_native(ctx, &req.asset);
    let dec = if native {
        num::BNB_DECIMALS
    } else {
        tokens.decimals(ctx, token).await.before_send()?
    };
    let units = num::to_units(req.amount, dec).ok_or_else(|| {
        ctx.err(
            ErrorCode::BadResponse,
            "сумма не переводится в единицы токена",
        )
        .before_send()
    })?;
    let slot = nonces.acquire_as(ctx, "перевод", &req.deal_id).await.before_send()?;
    let (target, data, value) = if native {
        native::reserve_ok(env, slot.from, (to, &Bytes::new()), units).await.before_send()?;
        (to, Bytes::new(), units)
    } else {
        let data = IERC20::transferCall { to, value: units }.abi_encode();
        (token, Bytes::from(data), U256::ZERO)
    };
    // Решение 613: ошибка без факта транзакции и не «исход неизвестен» — перевод не ушёл ни в один канал (exec/txs.rs send).
    let d = txs::send(env, &slot, target, data, value, txs::Goal::Withdraw, None).await.before_send()?;
    drop(slot);
    match d.chain.outcome {
        TxOutcome::Included => {}
        TxOutcome::Reverted => {
            return Err(ctx
                .err(
                    ErrorCode::WithdrawRejected,
                    format!("Перевод откатился в блоке, tx {}", d.chain.hash),
                )
                .with_tx(d.chain));
        }
        TxOutcome::Replaced => {
            // Nonce занят, своей квитанции нет: перевод мог уйти — повтор вывода опасен. «Чем найти» с хешами отмен
            // (ветка t49/withdraw-cancel): позднее выяснение (resolve_withdraw.rs) — чья квитанция заняла nonce.
            let seed = swap_ctx::with_cancels(swap_ctx::seed(&d.chain, d.tip_bnb), &d.cancels);
            return Err(ctx
                .err(
                    ErrorCode::OutcomeUnknown,
                    format!("Исход перевода tx {} неизвестен (nonce занят, квитанции нет) — нужна ручная проверка", d.chain.hash),
                )
                .with_tx(d.chain)
                .pending(seed));
        }
        _ => {
            // Решение 236, дополнение п. 4: одиночная транзакция «не попала» — только когда nonce занят нашей отменой в
            // блоке (send/track_util.rs landed): вывода нет, исход известен — тот же код и факт, что у позднего
            // выяснения (exec/single_rebuild.rs withdraw_cancelled).
            let by = d.cancel.as_ref().map_or(String::new(), |(h, _)| {
                format!(" — nonce занят отменой {h}: вывода нет")
            });
            return Err(ctx
                .err(
                    ErrorCode::TxNotIncluded,
                    format!("Перевод не попал в блок, tx {}{by}", d.chain.hash),
                )
                .with_tx(d.chain));
        }
    }
    // Решение 416: тикер газа — прочитанный перед отправкой (gas_ticker.rs sent, решение 398).
    // Решение 611: перевод уже в блоке — тикер не прочитан — затрата не названа, а не ошибка, по которой он повторился бы.
    let gas_t = super::super::gas_ticker::sent_or_log(ctx, d.chain.hash).await;
    let fee = d
        .chain
        .gas_bnb
        .zip(gas_t)
        .map(|(g, t)| Cost::new(CostKind::TransferGas, g, t, false));
    Ok(transfer(
        ctx,
        req.asset,
        req.network,
        req.amount,
        TransferStatus::Sent,
        d.chain.hash,
        fee,
    ))
}

/// Адрес токена монеты. Ошибки: NotConfigured — у монеты нет адреса в сети площадки (аудит 28.11.2026: в тексте —
/// сеть площадки dex.chain, не зашитое «BSC»; не задана — id площадки).
pub fn token(ctx: &Ctx, a: &Asset) -> GatewayResult<Address> {
    a.contract.ok_or_else(|| {
        let net = ctx.text("dex.chain").unwrap_or_else(|_| ctx.venue().0);
        ctx.err(
            ErrorCode::NotConfigured,
            format!("{}: нет адреса контракта в сети {net}", a.ticker),
        )
    })
}

/// Сеть запроса — сеть площадки (venue.bsc_network — историческое имя, у Base/Ethereum — их сеть). Ошибки: NotConfigured, InvalidAddress (другая сеть).
pub fn same_network(ctx: &Ctx, network: &str) -> GatewayResult<()> {
    let ours = ctx.text("venue.bsc_network")?;
    if network != ours {
        return Err(ctx.err(
            ErrorCode::InvalidAddress,
            format!("Кошелёк DEX работает только в сети {ours}, запрошена {network}"),
        ));
    }
    Ok(())
}

/// Перевод в формате ядра. Ошибок нет.
pub fn transfer(
    ctx: &Ctx,
    asset: Asset,
    network: String,
    amount: Decimal,
    status: TransferStatus,
    hash: B256,
    fee: Option<Cost>,
) -> Transfer {
    Transfer {
        venue: ctx.venue(),
        asset,
        network,
        amount,
        status,
        venue_ref: hash.to_string(),
        tx_hash: Some(hash.to_string()),
        fee,
        updated_at: Utc::now(),
    }
}
