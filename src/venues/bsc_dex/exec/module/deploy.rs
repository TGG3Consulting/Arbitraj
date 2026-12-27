//! Файл: venues/bsc_dex/exec/module/deploy.rs
//! Что делает: решение 610 — размещение модуля рынка ТОЛЬКО по кнопке человека с подтверждением, тем же путём служебных
//! транзакций, что исполнитель и заёмщик (exec/executor/deploy.rs, exec/flash/deploy.rs): оценка (газ создания, цена как
//! у сделки, плата L1, будущий адрес, аргументы, SHA-256 данных транзакции) → очередь кошелька (exec/txs.rs) с пределом
//! цены газа из окна → квитанция → сверка: keccak кода по адресу = ожидаемому (args.rs) → запись dex.module_runtime_hashes
//! и dex.router этого DEX. Под местом в очереди размещение собирается заново: настройка сменилась — отказ. Не сошёлся код
//! — ничего не записывается. record — та же сверка и запись для модуля, уже стоящего по адресу (исход отправки был
//! неизвестен; размещён не ботом). Исход неизвестен — в ошибке, журнале и уведомлении будущий адрес модуля и что делать.
//! Два размещения одного DEX сразу (разные кошельки) — второе отказ (busy.rs). В журнал — адрес и хеш, без сумм.
//! Кто вызывает: venue_module.rs. От чего зависит: exec/module/{args, busy, unknown}.rs, exec/{txs, tx_fee}.rs, send/{tx, gas_mode}.rs,
//! node/{rpc, op_fees, chain_seen}.rs, wallet/{signer, nonce}.rs.
//! Решения 704, 705: у DEX, торгующей и без модуля (EtherVista, Ring), запись меняет и dex.kind (вид с шагом исполнителя); у Ring
//! официальный роутер переходит из dex.router в dex.quoter.
//! Настройки: пишет dex.router, dex.module_runtime_hashes, dex.kind, dex.quoter [DEX]; dex.gas_ticker; через вызываемые — send.*, channel.*.
//! Уведомление: module.deployed.

use alloy_primitives::{Address, B256, Bytes, TxKind, U256, keccak256};
use serde_json::json;

use crate::core::types::TxOutcome;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::modules::{ModuleDeployReq, ModulePlaced, ModuleQuote};
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::super::super::allow::revoke::CAP_WORD;
use super::super::super::ctx::Ctx;
use super::super::super::node::{chain_seen, op_fees, rpc};
use super::super::super::pools::kind_chain;
use super::super::super::send::{self, gas_mode, tx};
use super::super::super::wallet::{nonce::Nonces, signer};
use super::super::txs::{self, Env};
use super::super::{executor::deploy::next_nonce, tx_fee};
use super::args::{self, Plan};
use super::code::{self, Spec};
use super::{busy::Busy, unknown::created};

const ROUTER: &str = "dex.router";
const HASHES: &str = "dex.module_runtime_hashes";
const KIND: &str = "dex.kind";
const BY: &str = "размещение модуля"; // кто меняет — история настроек

/// Размещение DEX, у которого модуля ещё нет. Ошибки: как args::plan; NotApplicable — модуль уже записан (dex.router).
pub fn fresh(ctx: &Ctx, id: &str) -> GatewayResult<Plan> {
    let p = args::plan(ctx, id)?;
    // Решение 705: у вида до размещения dex.router — официальный роутер, а не модуль.
    if upgrade(ctx, id).is_some_and(|s| s.official.is_some()) {
        return Ok(p);
    }
    match ctx.dex_addr(ROUTER, id) {
        // Решение 707 (Н5): запись прошлого модуля Ring оборвалась после вида — в dex.router ещё официальный роутер, продолжаем.
        Ok(a) if cut_short(ctx, id, a) => Ok(p),
        Ok(a) => {
            let why = format!("модуль DEX {id} уже записан: {ROUTER} = {a:#x} — чтобы разместить новый, очистите {ROUTER}");
            Err(ctx.err(ErrorCode::NotApplicable, why))
        }
        Err(e) if e.code == ErrorCode::NotConfigured => Ok(p),
        Err(e) => Err(e),
    }
}

/// Запись размещения оборвалась между видом и dex.router: у вида с модулем `router` — ещё официальный. Ошибок нет.
fn cut_short(ctx: &Ctx, id: &str, router: Address) -> bool {
    let spec = ctx.dex_text(KIND, id).ok().and_then(|k| code::spec(&k));
    spec.and_then(|s| s.official).is_some_and(|name| ctx.dex_addr(name, id).is_ok_and(|a| a == router))
}

/// Модуль DEX, чей вид — ещё «до размещения» (решения 704, 705): запись модуля сменит dex.kind. Ошибок нет.
fn upgrade(ctx: &Ctx, id: &str) -> Option<&'static Spec> {
    let kind = ctx.dex_text(KIND, id).ok()?;
    code::spec(&kind).filter(|s| s.before == Some(kind.as_str()))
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
        Some(oracle.for_tx(ctx, env.heads.fresh(ctx)?.number, gas, raw, true).await?)
    } else {
        None
    };
    Ok(ModuleQuote {
        dex: id.to_string(),
        module: p.module.to_string(),
        chain_id: p.chain_id,
        wallet,
        nonce,
        address: wallet.create(nonce),
        gas,
        gas_price_wei: price.to_string(),
        l1_fee_wei: extra.map(|v| v.to_string()),
        gas_ticker: ctx.text("dex.gas_ticker").unwrap_or_default(),
        args: p.args,
        sha256: p.sha256,
        bytecode_len: p.data.len(),
        solc: p.solc,
        runtime_hash: p.runtime_hash,
        note: note(ctx, id),
    })
}

/// Почему DEX не подключится и с модулем: её строка справочника помечена (kind_chain.rs allowed). Ошибок нет.
pub fn note(ctx: &Ctx, id: &str) -> Option<String> {
    kind_chain::allowed(ctx, id).err().map(|_| format!("У DEX {id} нет официального источника адреса — она помечена в справочнике «Первый запуск»"))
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

/// Исход отправки неизвестен: к тексту — адрес, где появится модуль, и что делать (П2). Ошибок нет.
fn unknown(mut e: GatewayError, (from, slot): (Address, u64)) -> GatewayError {
    let address = created(from, slot, e.tx.as_deref());
    let what = format!("Модуль, если транзакция попала в блок, стоит по адресу {address:#x}: не размещайте заново — найдите транзакцию и нажмите «Записать после проверки»");
    e.message = format!("{}. {what}", e.message);
    e
}

/// Итог размещения — в журнал и уведомлением: вкладку могли закрыть. Ошибок нет.
pub(super) async fn tell(ctx: &Ctx, env: &Env, ok: bool, text: &str) {
    ctx.log(if ok { Level::Info } else { Level::Error }, "dex.module", text.to_string(), None).await;
    env.stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "module.deployed".into(), text: text.to_string() });
}

/// Размещение по подтверждению. Ошибки: как quote и confirmed; NotApplicable — модуль этого DEX уже размещается;
/// отправка (каналы, nonce, OutcomeUnknown — с будущим адресом модуля).
pub async fn deploy(ctx: &Ctx, (env, nonces): (&Env, &Nonces), r: &ModuleDeployReq) -> GatewayResult<ModulePlaced> {
    let id = r.dex.as_str();
    let _busy = Busy::take(ctx, id)?;
    confirmed(ctx, &fresh(ctx, id)?, r)?;
    let slot = nonces.acquire_as(ctx, "размещение модуля", "").await?;
    // Пока ждали место в очереди, могли смениться настройки или уйти такое же размещение.
    let p = fresh(ctx, id)?;
    let cap = confirmed(ctx, &p, r)?;
    let nonce = slot.nonce(ctx).await?;
    let call = (TxKind::Create, p.data.clone(), U256::ZERO);
    let d = match txs::send_capped(env, &slot, call, txs::Goal::Deploy, None, Some(cap)).await {
        Err(e) if e.code == ErrorCode::NoRoute && e.message.contains(CAP_WORD) => {
            return Err(ctx.err(ErrorCode::NotApplicable, "газ вырос выше вашего предела — модуль не размещён, оцените заново"));
        }
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let e = unknown(e, (slot.from, nonce));
            tell(ctx, env, false, &e.message).await;
            return Err(e);
        }
        other => other?,
    };
    let address = created(slot.from, nonce, Some(&d.chain));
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
    tell(ctx, env, saved, &text).await;
    Ok(ModulePlaced { address, chain: Some(d.chain), saved, text })
}

/// Записать модуль, уже стоящий по адресу. Ошибки: как fresh и accept; NotApplicable — модуль этого DEX размещается.
pub async fn record(ctx: &Ctx, id: &str, address: Address) -> GatewayResult<ModulePlaced> {
    let _busy = Busy::take(ctx, id)?;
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
    let up = upgrade(ctx, id).is_some();
    save(ctx, id, address, have).await?;
    Ok(format!("код по адресу {address:#x} совпал со сборкой репозитория ({have:#x}); записаны {ROUTER} и {HASHES} DEX {id}{}", if up { ", вид DEX — с шагом исполнителя" } else { "" }))
}

/// Пишет хеш и затем адрес: DEX подключается только с обоими. Список хешей описывает код по одному dex.router, а он
/// сейчас пуст (fresh): прежние хеши — от модуля, адреса которого уже нет, поэтому новый хеш их заменяет, а не дописывается.
/// У книг это обязательно — шаг берёт модуль только при ОДНОМ хеше (exec/executor/entry_module.rs pinned_module_target).
/// Хеш уже в списке (o1 — список справочника) — список прежний, кроме книг. Ошибки: Internal — отказ записи.
pub(super) async fn save(ctx: &Ctx, id: &str, address: Address, hash: B256) -> GatewayResult<()> {
    let list = ctx.dex_list(HASHES, id).unwrap_or_default();
    let has = list.iter().any(|h| h.parse::<B256>().is_ok_and(|h| h == hash));
    let book = matches!(ctx.dex_text("dex.kind", id).as_deref(), Ok("clober_v1_module" | "lighter_v1_module" | "mangrove_module"));
    let keep = has && (list.len() == 1 || !book);
    let hashes = (!keep).then(|| (HASHES, json!([format!("{hash:#x}")])));
    // Решения 704, 705: официальный роутер — на своё место, затем вид с шагом исполнителя и последним dex.router: на его смену подписка
    // пересобирается (resubscribe.rs) и берёт пулы уже нового вида. Обрыв на любом шаге безопасен (решение 707, Н5): до вида DEX торгует
    // как раньше, после вида без dex.router — не подключена; повторная запись того же адреса доводит до конца (fresh, cut_short).
    let up = upgrade(ctx, id);
    let official = match up.and_then(|s| s.official) {
        Some(name) => Some((name, json!(format!("{:#x}", ctx.dex_addr(ROUTER, id)?)))),
        None => None,
    };
    let kind = up.map(|s| (KIND, json!(s.kind)));
    for (name, value) in official.into_iter().chain(hashes).chain(kind).chain([(ROUTER, json!(format!("{address:#x}")))]) {
        if let Err(e) = ctx.settings.set(name, Scope::Dex(id.to_string()), Some(value), BY).await {
            return Err(ctx.err(ErrorCode::Internal, format!("модуль {address:#x} стоит и проверен, но {name} не записана: {e:?}. Не размещайте заново: введите этот адрес и нажмите «Записать после проверки»")));
        }
    }
    Ok(())
}
