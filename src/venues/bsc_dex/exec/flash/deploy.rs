//! Файл: venues/bsc_dex/exec/flash/deploy.rs
//! Что делает: решение 566 (4.5 «Развёртывание», Б3, 14.3) — развёртывание заёмщика FlashCycle кошелька ТОЛЬКО по кнопке
//! человека с подтверждением (как exec/executor/deploy.rs): оценка (газ транзакции создания, цена как у сделки,
//! стоимость, будущий адрес = кошелёк.create(nonce), SHA-256 подтверждения — код заёмщика + код исполнителя выбранной
//! версии dex.executor_deploy_version) и отправка через очередь кошелька существующими каналами (exec/txs.rs).
//! Отказ первым, до ключа и сети: (1) кошелёк привязан к строке не DEX ↔ DEX (Б3); (2) запись живой симуляции заёмщика
//! сети не приняла ни одного кредитора (deploy_gate.rs); (3) исполнитель выбранной версии не принят на живых пулах
//! (exec/executor/deploy_gate.rs). После блока — полная сверка (flash/onchain.rs inspect: код заёмщика, владельцы,
//! исполнитель внутри); прошла — адрес, исполнитель и версия записываются у кошелька (допущен), уведомление
//! borrower.deployed; не прошла — адрес не записывается, причина в итоге.
//! Кто вызывает: venue_flash.rs (dex_borrower_quote / dex_borrower_deploy).
//! От чего зависит: exec/flash/{code, deploy_gate, onchain}.rs, exec/executor/{code, deploy, deploy_gate}.rs,
//! exec/{txs, tx_fee}.rs, send/{mod, tx, gas_mode}.rs, node/{op_fees, chain_seen}.rs, wallet/{signer, nonce}.rs, num.rs.
//! Настройки: dex.native_wrapped (обёртка в конструктор исполнителя), dex.executor_deploy_version; через вызываемые —
//! send.*, channel.*.
//! Уведомление: borrower.deployed.

use alloy_primitives::{Address, Bytes, TxKind, U256};

use crate::core::types::{ExecutorDeployQuote, ExecutorDeployed, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::super::ctx::Ctx;
use super::super::super::num;
use super::super::super::quote::Quoting;
use super::super::super::send::{self, gas_mode, tx};
use super::super::super::wallet::nonce::Nonces;
use super::super::super::wallet::signer;
use super::super::executor::code::{self as exec_code, Version};
use super::super::executor::deploy::next_nonce;
use super::super::txs::{self, Env};
use super::{code, deploy_gate, onchain};

/// Что делает: причина запрета развёртывания (Б3, запись заёмщика, приёмка исполнителя). None — разрешено. Ошибок нет.
pub fn refusal(ctx: &Ctx) -> Option<String> {
    let id = ctx.account.as_deref()?;
    ctx.settings
        .accounts()
        .flash_refusal(id)
        .or_else(|| deploy_gate::for_ctx(ctx))
        .or_else(|| super::super::executor::deploy_gate::for_ctx(ctx))
}

/// Что делает: версия исполнителя внутри, обёртка и код транзакции создания. Ошибки: NotConfigured (версия, обёртка),
/// Internal (артефакты).
fn bytecode(ctx: &Ctx) -> GatewayResult<(Version, Address, Bytes)> {
    let v = exec_code::deploy_version(ctx).map_err(|e| ctx.err(ErrorCode::NotConfigured, e))?;
    let w = ctx.addr("dex.native_wrapped").map_err(|_| {
        ctx.not_set("dex.native_wrapped", "развёртывание заёмщика: не задана dex.native_wrapped (обёртка в исполнитель внутри)")
    })?;
    let bin = code::creation(v, w).map_err(|m| ctx.err(ErrorCode::Internal, m))?;
    Ok((v, w, bin))
}

/// Что делает: оценка развёртывания — ничего не отправляет. Возвращает: ExecutorDeployQuote (warning — причина запрета).
/// Ошибки: ключ кошелька, настройки, каналы, узел.
pub async fn quote(q: &Quoting, env: &Env) -> GatewayResult<ExecutorDeployQuote> {
    let ctx = &q.ctx;
    let wallet = signer::address(ctx)?;
    let (version, wnative, bin) = bytecode(ctx)?;
    let nonce = next_nonce(ctx, wallet).await?;
    let gas = tx::limit(ctx, wallet, TxKind::Create, &bin, U256::ZERO).await?;
    let ready = send::select(ctx, &env.stats)?;
    let price = env.gas.wei(ctx, &env.heads).await?.max(send::gas_floor(&ready));
    let extra = if gas_mode::read(ctx)? == gas_mode::GasMode::OpStack {
        let oracle = super::super::super::node::op_fees::Oracle::read(ctx)?;
        let p = super::super::tx_fee::price(env, &ready, None).await?;
        let chain = super::super::super::node::chain_seen::ensure(ctx).await?;
        let raw = p.unsigned(ctx, chain, nonce, gas, (TxKind::Create, U256::ZERO, bin.clone()))?;
        oracle.for_tx(ctx, env.heads.fresh(ctx)?.number, gas, raw, true).await?
    } else {
        U256::ZERO
    };
    let wei = price.saturating_mul(U256::from(gas)).saturating_add(extra);
    let cost_bnb = num::to_decimal(wei, num::BNB_DECIMALS)
        .ok_or_else(|| ctx.err(ErrorCode::BadResponse, format!("газ {wei} wei не переводится в число")))?;
    Ok(ExecutorDeployQuote {
        venue: ctx.venue(),
        wallet,
        nonce,
        address: wallet.create(nonce),
        gas,
        gas_price_wei: price.to_string(),
        cost_bnb,
        cost_usdt: None,
        bytecode_sha256: code::deploy_sha256(version),
        solc: code::solc().to_string(),
        bytecode_len: bin.len(),
        wnative,
        note: Some(format!("заёмщик FlashCycle с исполнителем {} внутри", version.label())),
        warning: refusal(ctx),
        classes: Vec::new(),
    })
}

/// Что делать человеку, если итог развёртывания не установлен: адрес будущего заёмщика и запрет размещать второй. Ошибок нет.
fn found_at(address: Address) -> String {
    format!("заёмщик, если транзакция попала в блок, стоит по адресу {address:#x}: не размещайте заново — найдите транзакцию, запишите адрес у кошелька и нажмите «Проверить подключение»")
}

/// Ошибка отправки: исход неизвестен — с found_at; прочие — как есть (транзакция не ушла). Ошибок нет.
fn with_address(mut e: GatewayError, address: Address) -> GatewayError {
    if e.code == ErrorCode::OutcomeUnknown {
        e.message = format!("{}; {}", e.message, found_at(address));
    }
    e
}

/// Что делает: развёртывание. Принимает: котировку, окружение отправки, очередь кошелька, подтверждённые человеком
/// (SHA-256, обёртка). Возвращает: итог (адрес, транзакция, сверка). Ошибки: NotApplicable — запрет (Б3, записи);
/// QuoteMismatch — хеш или обёртка не те; Internal, ключ, каналы, узел; OutcomeUnknown — с будущим адресом (и в журнал).
pub async fn deploy(q: &Quoting, env: &Env, nonces: &Nonces, (sha, wn): (&str, Address)) -> GatewayResult<ExecutorDeployed> {
    let ctx = &q.ctx;
    let id = ctx.bound()?.to_string();
    if let Some(why) = refusal(ctx) {
        return Err(ctx.err(ErrorCode::NotApplicable, why));
    }
    let (version, wnative, bin) = bytecode(ctx)?;
    if !sha.eq_ignore_ascii_case(&code::deploy_sha256(version)) || wn != wnative {
        let why = "код заёмщика / исполнителя или обёртка не те, что подтверждены — запросите оценку заново";
        return Err(ctx.err(ErrorCode::QuoteMismatch, why));
    }
    let slot = nonces.acquire(ctx).await?;
    let nonce = slot.nonce(ctx).await?;
    let (wallet, address) = (slot.from, slot.from.create(nonce));
    let d = match txs::send(env, &slot, TxKind::Create, bin, U256::ZERO, false, None).await {
        Ok(d) => d,
        Err(e) => {
            let e = with_address(e, address);
            if e.code == ErrorCode::OutcomeUnknown {
                // Вкладку могли закрыть: ошибка обработчика никому не видна.
                tell(ctx, env, false, &e.message).await;
            }
            return Err(e);
        }
    };
    drop(slot);
    let checked = if d.chain.outcome == TxOutcome::Included {
        // Заёмщик уже в сети: сбой узла при сверке не должен потерять его адрес.
        let got = onchain::inspect(ctx, address, wallet).await;
        got.unwrap_or_else(|e| Err(format!("сверка не выполнена ({}); {}", e.message, found_at(address))))
    } else {
        Err(format!("развёртывание не состоялось: {:?}", d.chain.outcome))
    };
    let (code_ok, text) = match checked {
        Ok((exec, v, what)) => {
            let acc = ctx.settings.accounts();
            let b = format!("{address:#x}");
            let saved = async {
                acc.set_borrower(ctx.place.id, &id, Some(b.clone()), "развёртывание заёмщика").await?;
                let pair = (Some(format!("{exec:#x}")), Some(v.label().to_string()));
                acc.set_borrower_checked(ctx.place.id, &id, &b, pair, "развёртывание заёмщика").await
            }
            .await;
            match saved {
                Ok(_) => (true, format!("Заёмщик FlashCycle развёрнут и записан у кошелька (tx {}): {what}", d.chain.hash)),
                Err(e) => (true, format!("Заёмщик {b} развёрнут (tx {}), но не записан у кошелька: {e}", d.chain.hash)),
            }
        }
        Err(why) => (false, format!("Заёмщик по адресу {address:#x} не принят (tx {}): {why} — адрес не записан", d.chain.hash)),
    };
    tell(ctx, env, code_ok, &text).await;
    Ok(ExecutorDeployed { venue: ctx.venue(), address, chain: d.chain, code_ok, text })
}

/// Итог — в журнал и уведомлением borrower.deployed. Ошибок нет.
async fn tell(ctx: &Ctx, env: &Env, ok: bool, text: &str) {
    ctx.log(if ok { Level::Info } else { Level::Error }, "dex.borrower", text.to_string(), None).await;
    env.stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "borrower.deployed".into(), text: text.to_string() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_outcome_names_the_borrower_address() {
        let address = Address::repeat_byte(0xab);
        let error = |code| with_address(GatewayError::new(code, None, "причина"), address).message;
        let text = error(ErrorCode::OutcomeUnknown);
        assert!(text.contains(&format!("{address:#x}")) && text.contains("не размещайте заново"), "{text}");
        assert_eq!(error(ErrorCode::ChannelRejected), "причина", "транзакция не ушла — адреса нет");
    }
}
