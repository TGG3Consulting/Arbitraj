//! Файл: venues/bsc_dex/allow/revoke.rs
//! Что делает: решение 586 — отзыв неиспользуемого разрешения кошелька только по кнопке владельца: оценка (кому уходит
//! транзакция, газ, цена как у сделки, стоимость в нативной монете сети) и отправка тем же путём служебных транзакций,
//! что развёртывание заёмщика (exec/flash/deploy.rs: очередь кошелька, exec/txs.rs). ERC-20 — approve(получатель, 0)
//! на адрес монеты; внутри Permit2 — Permit2.lockdown([(монета, получатель)]) (сумма 0, документация Uniswap Permit2,
//! allow/read.rs). Запрет (guard): получатель используется сейчас (allow/used.rs), отзыв мешает незавершённой сделке
//! (allow/hold.rs), адрес транзакции — не Permit2 площадки. Запрет и остаток проверяются до очереди кошелька и ещё раз
//! под местом в ней: сделка читает allowance тоже под своим местом (exec/trade_direct.rs, exec/cycle_exec.rs), поэтому
//! отзыв не попадает между её чтением и обменом. История (прежний ли получатель, прежние Permit2) читается один раз, до
//! очереди (Known). Цена газа — не выше предела, подтверждённого человеком в окне. Остаток 0 — транзакции нет (повторное
//! нажатие безвредно). После — остаток на голове и запись журнала dex.allowance; исход неизвестен — тоже запись (doubt.rs).
//! Кто вызывает: venue_allow.rs. От чего зависит: allow/{read, spenders, used, hold, doubt}.rs, exec/{txs, tx_fee}.rs, send/{tx,
//! gas_mode}, node/{rpc, op_fees, chain_seen}.rs, wallet/{signer, nonce}.rs, num.rs.
//! Настройки: dex.gas_ticker; через вызываемые — send.*, channel.*.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, TxKind, U256};
use serde_json::json;

use crate::core::types::TxOutcome;
use crate::gateway::allowances::{AllowanceKind, OpenNow, RevokeQuote, RevokeReq, Revoked};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::executor::deploy::next_nonce;
use super::super::exec::tx_fee;
use super::super::exec::txs::{self, Env};
use super::super::node::abi::IERC20;
use super::super::node::rpc;
use super::super::num;
use super::super::pools::registry::Registry;
use super::super::send::{self, gas_mode, tx};
use super::super::wallet::{nonce::Nonces, signer};
use super::doubt::doubt;
use super::hold;
use super::read::{IPermit2Lock, amount_of, call_of};
use super::spenders;
use super::used::Used;

/// Транзакция отзыва: адрес, данные, запись для окна. None — у разрешения Permit2 нет адреса Permit2 (via). Ошибок нет.
pub fn call_data(r: &RevokeReq) -> Option<(Address, Bytes, String)> {
    match r.kind {
        AllowanceKind::Erc20 => {
            let c = IERC20::approveCall { spender: r.spender, value: U256::ZERO };
            Some((r.token, Bytes::from(c.abi_encode()), format!("approve({:#x}, 0)", r.spender)))
        }
        AllowanceKind::Permit2 => {
            let pair = IPermit2Lock::TokenSpenderPair { token: r.token, spender: r.spender };
            let c = IPermit2Lock::lockdownCall { approvals: vec![pair] };
            Some((r.via?, Bytes::from(c.abi_encode()), format!("lockdown([({:#x}, {:#x})])", r.token, r.spender)))
        }
    }
}

/// call_data или NotApplicable. Ошибки: NotApplicable — нет адреса Permit2.
fn data(ctx: &Ctx, r: &RevokeReq) -> GatewayResult<(Address, Bytes, String)> {
    call_data(r).ok_or_else(|| ctx.err(ErrorCode::NotApplicable, "разрешение Permit2 без адреса Permit2"))
}

/// Остаток разрешения сейчас (минимальные единицы). Ошибки: узел, ответ не по ABI.
async fn left(ctx: &Ctx, wallet: Address, r: &RevokeReq) -> GatewayResult<U256> {
    let (to, data) = call_of(wallet, r.token, r.spender, r.via.filter(|_| r.kind == AllowanceKind::Permit2));
    let raw: Bytes = rpc::call(ctx, "eth_call", json!([{ "to": to, "input": data }, "latest"])).await?;
    amount_of(r.kind, &Ok(raw)).map(|(a, ..)| a).ok_or_else(|| ctx.err(ErrorCode::BadResponse, "остаток разрешения: ответ не по ABI"))
}

/// Что известно из истории до очереди кошелька: прежний ли получатель, Permit2 площадки (текущие и прежние).
pub(super) struct Known {
    former: bool,
    permit2: Vec<Address>,
}

/// Читает историю настроек и кошельков (один раз на отзыв). Ошибки: база, dex_suffix.
pub(super) async fn known(ctx: &Ctx, r: &RevokeReq) -> GatewayResult<Known> {
    Ok(Known { former: spenders::former(ctx, r.spender).await?, permit2: spenders::permit2(ctx).await? })
}

/// Запрет отзыва (см. шапку). Базу и узел не читает. Ошибки: NotApplicable с причиной; запись кошелька.
pub(super) fn guard(ctx: &Ctx, reg: &Registry, r: &RevokeReq, k: &Known, open: OpenNow<'_>) -> GatewayResult<()> {
    let no = |why: String| Err(ctx.err(ErrorCode::NotApplicable, why));
    let via = r.via.filter(|_| r.kind == AllowanceKind::Permit2);
    if let Some(p) = via.filter(|p| !k.permit2.contains(p)) {
        return no(format!("{p:#x} — не Permit2 этой площадки (dex.permit2, smart.permit2, текущие и прежние значения)"));
    }
    if Used::read(ctx)?.has(reg, r.spender, via) {
        return no(format!("получатель {:#x} используется сейчас — отзыв сломал бы следующую сделку", r.spender));
    }
    match hold::why(&open(), r.token, k.former) {
        Some(why) => no(why),
        None => Ok(()),
    }
}

/// Предел цены газа из окна подтверждения. Ошибки: NotApplicable — не задан или не число.
fn cap(ctx: &Ctx, r: &RevokeReq) -> GatewayResult<U256> {
    let v = r.max_gas_price_wei.as_deref().and_then(|s| s.trim().parse::<U256>().ok()).filter(|v| !v.is_zero());
    v.ok_or_else(|| ctx.err(ErrorCode::NotApplicable, "не задан предел цены газа (max_gas_price_wei) — подтвердите его в окне"))
}

/// Слово отказа exec/txs.rs send_capped по пределу цены (там оно о паре — человеку в окне непонятно).
pub(in crate::venues::bsc_dex) const CAP_WORD: &str = "maxGasPrice";

/// Отказ по пределу: газ вырос с момента оценки. Ошибок нет.
pub(super) fn risen(ctx: &Ctx, now: U256, cap: U256) -> GatewayError {
    let gwei = |v: U256| num::to_decimal(v, 9).map_or_else(|| format!("{v} wei"), |d| format!("{} Gwei", d.normalize()));
    let why = format!("газ вырос, оцените заново: сейчас {}, ваш предел {} — отзыв не отправлен", gwei(now), gwei(cap));
    ctx.err(ErrorCode::NotApplicable, why)
}

/// Оценка отзыва — ничего не отправляет. Ошибки: NotApplicable (используется), ключ, настройки, каналы, узел.
pub async fn quote(ctx: &Ctx, env: &Env, reg: &Registry, r: &RevokeReq, open: OpenNow<'_>) -> GatewayResult<RevokeQuote> {
    guard(ctx, reg, r, &known(ctx, r).await?, open)?;
    let wallet = signer::address(ctx)?;
    let (to, data, text) = data(ctx, r)?;
    let gas = tx::limit(ctx, wallet, TxKind::Call(to), &data, U256::ZERO).await?;
    let ready = send::select(ctx, &env.stats)?;
    let p = tx_fee::price(env, &ready, None).await?;
    let price = p.cap();
    let extra = if gas_mode::read(ctx)? == gas_mode::GasMode::OpStack {
        let oracle = super::super::node::op_fees::Oracle::read(ctx)?;
        let chain = super::super::node::chain_seen::ensure(ctx).await?;
        let nonce = next_nonce(ctx, wallet).await?;
        let raw = p.unsigned(ctx, chain, nonce, gas, (TxKind::Call(to), U256::ZERO, data.clone()))?;
        oracle.for_tx(ctx, env.heads.fresh(ctx)?.number, gas, raw, true).await?
    } else {
        U256::ZERO
    };
    let wei = price.saturating_mul(U256::from(gas)).saturating_add(extra);
    let cost = num::to_decimal(wei, num::BNB_DECIMALS)
        .ok_or_else(|| ctx.err(ErrorCode::BadResponse, format!("газ {wei} wei не переводится в число")))?;
    Ok(RevokeQuote {
        wallet,
        to,
        call: text,
        gas,
        gas_price_wei: price.to_string(),
        cost: cost.to_string(),
        gas_ticker: ctx.text("dex.gas_ticker").unwrap_or_default(),
        amount: left(ctx, wallet, r).await?.to_string(),
    })
}

/// Отзывать нечего — итог без транзакции. Ошибок нет.
fn nothing(r: &RevokeReq) -> Revoked {
    let text = format!("Разрешение {:#x} → {:#x} уже 0 — транзакция не нужна", r.token, r.spender);
    Revoked { chain: None, left: "0".into(), text }
}

/// Отзыв по подтверждению: остаток 0 — без транзакции; иначе транзакция, квитанция и остаток после.
/// Ошибки: как quote; отправка (каналы, nonce, OutcomeUnknown).
pub async fn revoke(ctx: &Ctx, (env, nonces): (&Env, &Nonces), reg: &Registry, r: &RevokeReq, open: OpenNow<'_>) -> GatewayResult<Revoked> {
    let (known, cap) = (known(ctx, r).await?, cap(ctx, r)?);
    guard(ctx, reg, r, &known, open)?;
    let wallet = signer::address(ctx)?;
    if left(ctx, wallet, r).await?.is_zero() {
        return Ok(nothing(r));
    }
    let (to, data, call) = data(ctx, r)?;
    let slot = nonces.acquire_as(ctx, "отзыв разрешения", "").await?;
    // Пока ждали место в очереди, могла начаться сделка, смениться настройка или уйти такой же отзыв.
    guard(ctx, reg, r, &known, open)?;
    if left(ctx, wallet, r).await?.is_zero() {
        return Ok(nothing(r));
    }
    let price = || async { GatewayResult::Ok(tx_fee::price(env, &send::select(ctx, &env.stats)?, None).await?.cap()) };
    let now = price().await?;
    if now > cap {
        return Err(risen(ctx, now, cap));
    }
    let sent = txs::send_capped(env, &slot, (TxKind::Call(to), data, U256::ZERO), txs::Goal::Approve, None, Some(cap)).await;
    // База выросла между проверкой и подписью: отправитель отказал по тому же пределу (NoRoute, без транзакции).
    let d = match sent {
        Err(e) if e.code == ErrorCode::NoRoute && e.message.contains(CAP_WORD) => {
            return Err(risen(ctx, price().await.unwrap_or(cap).max(cap), cap));
        }
        Err(e) => {
            if let Some(text) = doubt(&call, to, &e) {
                ctx.log(Level::Error, "dex.allowance", text, None).await;
            }
            return Err(e);
        }
        Ok(d) => d,
    };
    drop(slot);
    let after = left(ctx, wallet, r).await.map(|a| a.to_string()).unwrap_or_else(|e| format!("не прочитан: {}", e.message));
    let ok = d.chain.outcome == TxOutcome::Included && after == "0";
    let text = format!("Отзыв разрешения {call} на {to:#x} (tx {}): {:?}, остаток {after}", d.chain.hash, d.chain.outcome);
    ctx.log(if ok { Level::Info } else { Level::Warn }, "dex.allowance", text.clone(), None).await;
    Ok(Revoked { chain: Some(d.chain), left: after, text })
}
