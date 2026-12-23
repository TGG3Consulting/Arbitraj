//! Файл: venues/bsc_dex/exec/module/deploy.rs
//! Что делает: решение 610 — размещение модуля рынка ТОЛЬКО по кнопке человека с подтверждением, тем же путём служебных
//! транзакций, что исполнитель и заёмщик (exec/executor/deploy.rs, exec/flash/deploy.rs): оценка (газ создания, цена как
//! у сделки, стоимость, будущий адрес, аргументы, SHA-256 данных транзакции) → очередь кошелька (exec/txs.rs) с пределом
//! цены газа из окна → квитанция → сверка: keccak кода по адресу = ожидаемому (args.rs) → запись dex.module_runtime_hashes
//! и dex.router этого DEX. Под местом в очереди размещение собирается заново: настройка сменилась — отказ. Не сошёлся код
//! — ничего не записывается. record — та же сверка и запись для модуля, уже стоящего по адресу (исход отправки был
//! неизвестен; размещён не ботом). В журнал — адрес и хеш транзакции, без сумм.
//! Кто вызывает: venue_module.rs. От чего зависит: exec/module/args.rs, exec/{txs, tx_fee}.rs, send/{tx, gas_mode}.rs,
//! node/{rpc, op_fees, chain_seen}.rs, wallet/{signer, nonce}.rs, num.rs.
//! Настройки: пишет dex.router, dex.module_runtime_hashes [DEX]; dex.gas_ticker; через вызываемые — send.*, channel.*.
//! Уведомление: module.deployed.

use alloy_primitives::{Address, B256, Bytes, TxKind, U256, keccak256};
use serde_json::json;

use crate::core::types::TxOutcome;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::modules::{ModuleDeployReq, ModulePlaced, ModuleQuote};
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::super::super::allow::revoke::CAP_WORD;
use super::super::super::ctx::Ctx;
use super::super::super::node::{chain_seen, op_fees, rpc};
use super::super::super::num;
use super::super::super::pools::kind_chain;
use super::super::super::send::{self, gas_mode, tx};
use super::super::super::wallet::{nonce::Nonces, signer};
use super::super::executor::deploy::next_nonce;
use super::super::tx_fee;
use super::super::txs::{self, Env};
use super::args::{self, Plan};

const ROUTER: &str = "dex.router";
const HASHES: &str = "dex.module_runtime_hashes";
/// Кто меняет настройку (история настроек).
const BY: &str = "размещение модуля";

/// Размещение DEX, у которого модуля ещё нет. Ошибки: как args::plan; NotApplicable — dex.router уже задан.
pub fn fresh(ctx: &Ctx, id: &str) -> GatewayResult<Plan> {
    let p = args::plan(ctx, id)?;
    match ctx.dex_addr(ROUTER, id) {
        Ok(a) => {
            let why = format!("модуль DEX {id} уже записан: {ROUTER} = {a:#x} — чтобы разместить новый, очистите {ROUTER}");
            Err(ctx.err(ErrorCode::NotApplicable, why))
        }
        Err(e) if e.code == ErrorCode::NotConfigured => Ok(p),
        Err(e) => Err(e),
    }
}

/// Оценка размещения — ничего не отправляет. Ошибки: как fresh; ключ, каналы, узел (создание откатилось — текст).
pub async fn quote(ctx: &Ctx, env: &Env, id: &str) -> GatewayResult<ModuleQuote> {
    let p = fresh(ctx, id)?;
    let wallet = signer::address(ctx)?;
    let nonce = next_nonce(ctx, wallet).await?;
    let gas = tx::limit(ctx, wallet, TxKind::Create, &p.data, U256::ZERO).await?;
    let ready = send::select(ctx, &env.stats)?;
    let fee = tx_fee::price(env, &ready, None).await?;
    let price = fee.cap();
    let extra = if gas_mode::read(ctx)? == gas_mode::GasMode::OpStack {
        let oracle = op_fees::Oracle::read(ctx)?;
        let chain = chain_seen::ensure(ctx).await?;
        let raw = fee.unsigned(ctx, chain, nonce, gas, (TxKind::Create, U256::ZERO, p.data.clone()))?;
        oracle.for_tx(ctx, env.heads.fresh(ctx)?.number, gas, raw, true).await?
    } else {
        U256::ZERO
    };
    let wei = price.saturating_mul(U256::from(gas)).saturating_add(extra);
    let cost = num::to_decimal(wei, num::BNB_DECIMALS)
        .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "стоимость размещения не переводится в число"))?;
    Ok(ModuleQuote {
        dex: id.to_string(),
        module: p.module.to_string(),
        chain_id: p.chain_id,
        wallet,
        nonce,
        address: wallet.create(nonce),
        gas,
        gas_price_wei: price.to_string(),
        cost: cost.to_string(),
        gas_ticker: ctx.text("dex.gas_ticker").unwrap_or_default(),
        args: p.args,
        sha256: p.sha256,
        bytecode_len: p.data.len(),
        solc: p.solc,
        runtime_hash: p.runtime_hash,
        note: kind_chain::allowed(ctx, id).err(),
    })
}

/// Подтверждение человека против того, что уйдёт: SHA-256 данных транзакции и предел цены газа. Возвращает: предел.
/// Ошибки: QuoteMismatch — данные не те; NotApplicable — предел не задан.
pub fn confirmed(ctx: &Ctx, p: &Plan, r: &ModuleDeployReq) -> GatewayResult<U256> {
    if !r.sha256.trim().eq_ignore_ascii_case(&p.sha256) {
        let why = "код или аргументы модуля не те, что подтверждены (SHA-256 не совпал) — запросите оценку заново";
        return Err(ctx.err(ErrorCode::QuoteMismatch, why));
    }
    let cap = r.max_gas_price_wei.as_deref().and_then(|s| s.trim().parse::<U256>().ok()).filter(|v| !v.is_zero());
    cap.ok_or_else(|| ctx.err(ErrorCode::NotApplicable, "не задан предел цены газа (max_gas_price_wei) — подтвердите его в окне"))
}

/// Размещение по подтверждению. Ошибки: как quote и confirmed; отправка (каналы, nonce, OutcomeUnknown).
pub async fn deploy(ctx: &Ctx, (env, nonces): (&Env, &Nonces), r: &ModuleDeployReq) -> GatewayResult<ModulePlaced> {
    let id = r.dex.as_str();
    confirmed(ctx, &fresh(ctx, id)?, r)?;
    let slot = nonces.acquire_as(ctx, "размещение модуля", "").await?;
    // Пока ждали место в очереди, могли смениться настройки или уйти такое же размещение.
    let p = fresh(ctx, id)?;
    let cap = confirmed(ctx, &p, r)?;
    let address = slot.from.create(slot.nonce(ctx).await?);
    let call = (TxKind::Create, p.data.clone(), U256::ZERO);
    let d = match txs::send_capped(env, &slot, call, false, None, Some(cap)).await {
        Err(e) if e.code == ErrorCode::NoRoute && e.message.contains(CAP_WORD) => {
            return Err(ctx.err(ErrorCode::NotApplicable, "газ вырос выше вашего предела — модуль не размещён, оцените заново"));
        }
        other => other?,
    };
    // Место в очереди держится до записи адреса: такое же размещение, ждавшее его, увидит dex.router и откажет.
    let checked = if d.chain.outcome == TxOutcome::Included {
        accept(ctx, id, &p, address).await
    } else {
        Err(ctx.err(ErrorCode::SwapReverted, format!("транзакция: {:?}", d.chain.outcome)))
    };
    drop(slot);
    let (saved, text) = match checked {
        Ok(what) => (true, format!("Модуль {} размещён (tx {}): {what}", p.module, d.chain.hash)),
        Err(e) => (false, format!("Модуль {} по адресу {address:#x} не записан (tx {}): {}", p.module, d.chain.hash, e.message)),
    };
    ctx.log(if saved { Level::Info } else { Level::Error }, "dex.module", text.clone(), None).await;
    env.stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "module.deployed".into(), text: text.clone() });
    Ok(ModulePlaced { address, chain: Some(d.chain), saved, text })
}

/// Записать модуль, уже стоящий по адресу. Ошибки: как fresh и accept.
pub async fn record(ctx: &Ctx, id: &str, address: Address) -> GatewayResult<ModulePlaced> {
    let p = fresh(ctx, id)?;
    let what = accept(ctx, id, &p, address).await?;
    let text = format!("Модуль {}: {what}", p.module);
    ctx.log(Level::Info, "dex.module", text.clone(), None).await;
    Ok(ModulePlaced { address, chain: None, saved: true, text })
}

/// Сверка кода по адресу и запись в настройки DEX. Возвращает: текст. Ошибки: узел; InvalidAddress — кода нет или он не
/// тот; Internal — настройка не записалась.
async fn accept(ctx: &Ctx, id: &str, p: &Plan, address: Address) -> GatewayResult<String> {
    let code: Bytes = rpc::call(ctx, "eth_getCode", json!([address, "latest"])).await?;
    let have = keccak256(&code);
    if have != p.runtime_hash {
        let what = if code.is_empty() { "кода нет".to_string() } else { format!("код {have:#x}") };
        let why = format!("по адресу {address:#x} {what}, а у модуля {} с этими аргументами — {:#x}; адрес не записан", p.module, p.runtime_hash);
        return Err(ctx.err(ErrorCode::InvalidAddress, why));
    }
    save(ctx, id, address, have).await?;
    Ok(format!("код по адресу {address:#x} совпал со сборкой репозитория ({have:#x}); записаны {ROUTER} и {HASHES} DEX {id}"))
}

/// Пишет хеш (если его нет в списке) и затем адрес: DEX подключается только с обоими. Ошибки: Internal — отказ записи.
async fn save(ctx: &Ctx, id: &str, address: Address, hash: B256) -> GatewayResult<()> {
    let list = ctx.dex_list(HASHES, id).unwrap_or_default();
    let has = list.iter().any(|h| h.parse::<B256>().is_ok_and(|h| h == hash));
    let hashes = (!has).then(|| (HASHES, json!([format!("{hash:#x}")])));
    for (name, value) in hashes.into_iter().chain([(ROUTER, json!(format!("{address:#x}")))]) {
        if let Err(e) = ctx.settings.set(name, Scope::Dex(id.to_string()), Some(value), BY).await {
            return Err(ctx.err(ErrorCode::Internal, format!("модуль {address:#x} проверен, но {name} не записана: {e:?}")));
        }
    }
    Ok(())
}
