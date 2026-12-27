//! Файл: venues/bsc_dex/exec/module/args.rs
//! Что делает: решение 610 — что именно размещается для DEX: вид, сеть, аргументы конструктора. Аргументы — настройки DEX,
//! и каждая обязана совпасть со строкой справочника «Первый запуск» той же сети и того же вида
//! (config/first_run_dex.json): модуль навсегда привязан к адресам конструктора, опечатка — потерянный газ. Отказы:
//! • вида нет в списке code.rs; сеть площадки — не из справочника вида (чужая сеть);
//! • аргумент не задан — имя настройки; значение — не из справочника;
//! • хеш кода не из dex.module_runtime_hashes строки справочника, если они там есть (o1).
//!
//! Кто вызывает: exec/module/deploy.rs. От чего зависит: exec/module/code.rs, config/first_run_dex.json, ctx.rs.
//! Решение 704: immutable, которые конструктор читает сам (Spec.fixed), и адрес кошелька — в ожидаемом коде.
//! Настройки: dex.kind, dex.factory, dex.few_factory, dex.quoter, dex.pool_manager, dex.launch_roles [DEX]; dex.native_wrapped,
//! dex.evm_chain_id [площадка DEX].

use std::sync::LazyLock;

use alloy_primitives::{Address, B256, Bytes, U256, hex};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::modules::ModuleArg;

use super::super::super::ctx::Ctx;
use super::super::super::wallet::signer;
use super::code::{self, Source, Spec};

/// Строки справочника. Повреждён — пусто: размещения нет ни в одной сети.
static ROWS: LazyLock<Vec<Value>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../../../../config/first_run_dex.json")).unwrap_or_default());

/// Что размещается: модуль, сеть, аргументы, данные транзакции, их SHA-256, ожидаемый код в сети.
pub struct Plan {
    pub module: &'static str,
    pub chain_id: u64,
    pub args: Vec<ModuleArg>,
    pub data: Bytes,
    pub sha256: String,
    pub solc: String,
    pub runtime_hash: B256,
}

/// Адрес n-го крючка dex.launch_roles (записи «hook@адрес@хеш» по порядку). Ошибок нет: None — такого нет.
fn hook(roles: &[String], n: usize) -> Option<Address> {
    roles.iter().filter_map(|r| r.strip_prefix("hook@")).nth(n)?.split('@').next()?.parse().ok()
}

/// Значение аргумента в строке справочника. None — в строке его нет (dex.native_wrapped — настройка площадки).
fn listed(row: &Value, from: Source) -> Option<Address> {
    match from {
        Source::Dex(name) => row["settings"][name].as_str()?.parse().ok(),
        Source::Hook(n) => {
            let roles: Vec<String> = serde_json::from_value(row["settings"]["dex.launch_roles"].clone()).ok()?;
            hook(&roles, n)
        }
        Source::Venue(_) | Source::Kind(_) | Source::Wallet => None,
    }
}

/// Аргумент из настроек: (откуда, слово конструктора, адрес). Ошибки: NotConfigured с именем настройки.
fn read(ctx: &Ctx, id: &str, from: Source, wallet: Option<Address>) -> GatewayResult<(String, B256, Option<Address>)> {
    let (name, a) = match from {
        Source::Wallet => (
            "кошелёк размещения".to_string(),
            wallet.ok_or_else(|| ctx.err(ErrorCode::NotApplicable, "адрес кошелька размещения не известен — откройте секреты и выберите кошелёк"))?,
        ),
        Source::Kind(v) => return Ok(("dex.kind".into(), B256::from(U256::from(u8::from(v))), None)),
        Source::Dex(name) => (name.to_string(), ctx.dex_addr(name, id)?),
        Source::Venue(name) => (name.to_string(), ctx.addr(name)?),
        Source::Hook(n) => {
            let name = "dex.launch_roles";
            let a = hook(&ctx.dex_list(name, id)?, n)
                .ok_or_else(|| ctx.not_set(name, format!("{name} [dex:{id}]: нет крючка № {} (запись hook@адрес@хеш)", n + 1)))?;
            (name.to_string(), a)
        }
    };
    if a.is_zero() {
        return Err(ctx.not_set(&name, format!("{name}: нулевой адрес — модуль с ним не размещается")));
    }
    Ok((name, a.into_word(), Some(a)))
}

/// Строки справочника вида в сети площадки. Ошибки: NotConfigured — сеть площадки не известна; NotApplicable — чужая.
fn network(ctx: &Ctx, s: &Spec) -> GatewayResult<(u64, Vec<&'static Value>)> {
    let chain = ctx.chain_id().ok_or_else(|| {
        ctx.not_set("dex.evm_chain_id", "не задана dex.evm_chain_id — неизвестно, в какой сети размещать модуль")
    })?;
    let kind: Vec<_> = ROWS.iter().filter(|r| r["settings"]["dex.kind"].as_str().is_some_and(|k| k == s.kind || s.before == Some(k))).collect();
    let here: Vec<_> = kind.iter().copied().filter(|r| r["chain_id"] == chain).collect();
    if here.is_empty() {
        let mut nets: Vec<_> = kind.iter().filter_map(|r| r["network"].as_str()).collect();
        nets.dedup();
        let why = format!("{}: размещается только в сети {} (справочник «Первый запуск»), а у площадки dex.evm_chain_id = {chain}", s.module, nets.join(", "));
        return Err(ctx.err(ErrorCode::NotApplicable, why));
    }
    Ok((chain, here))
}

/// Есть ли у строки справочника допустимые хеши модуля и есть ли среди них `hash`. Ошибок нет.
fn hashes(row: &Value, hash: B256) -> Option<bool> {
    let list = row["settings"]["dex.module_runtime_hashes"].as_array().filter(|l| !l.is_empty())?;
    Some(list.iter().filter_map(Value::as_str).any(|h| h.parse() == Ok(hash)))
}

/// Что делает: собирает размещение модуля DEX `id` (см. шапку). Узел не читает. Ошибки: NotConfigured, NotApplicable,
/// Internal (сборка не сверена).
pub fn plan(ctx: &Ctx, id: &str) -> GatewayResult<Plan> {
    plan_as(ctx, id, signer::address(ctx).ok())
}

/// То же для кошелька `wallet` — владельца запаса модуля (решение 704). Ошибки: как plan; NotApplicable — адрес кошелька
/// нужен, а его нет.
pub fn plan_as(ctx: &Ctx, id: &str, wallet: Option<Address>) -> GatewayResult<Plan> {
    let no = |why: String| ctx.err(ErrorCode::NotApplicable, why);
    let kind = ctx.dex_text("dex.kind", id)?;
    let spec = code::spec(&kind).ok_or_else(|| no(format!("вид {kind} — без модуля, который размещает бот")))?;
    let (chain_id, mut rows) = network(ctx, spec)?;
    let (mut args, mut words) = (Vec::new(), Vec::new());
    for (name, from) in spec.args.iter().chain(spec.fixed) {
        let (setting, word, address) = read(ctx, id, *from, wallet)?;
        if let Some(a) = address.filter(|_| !matches!(from, Source::Venue(_) | Source::Wallet)) {
            rows.retain(|r| listed(r, *from) == Some(a));
            if rows.is_empty() {
                return Err(no(format!(
                    "{setting} = {a:#x}: у вида {kind} в справочнике сети такого значения нет — модуль навсегда привязан к адресам конструктора"
                )));
            }
        }
        let value = address.map_or_else(|| (word != B256::ZERO).to_string(), |a| format!("{a:#x}"));
        words.push((*name, word));
        if args.len() < spec.args.len() {
            args.push(ModuleArg { name: name.to_string(), from: setting, value });
        }
    }
    let internal = |why: String| ctx.err(ErrorCode::Internal, why);
    let built = code::built(spec.module).map_err(internal)?;
    let data = built.creation(&words[..spec.args.len()]).map_err(internal)?;
    let runtime_hash = built.runtime_hash(&words).map_err(internal)?;
    if rows.iter().all(|r| hashes(r, runtime_hash) == Some(false)) {
        return Err(no(format!("код модуля {runtime_hash:#x} не из dex.module_runtime_hashes справочника")));
    }
    let sha256 = hex::encode(Sha256::digest(&data));
    Ok(Plan { module: spec.module, chain_id, args, data, sha256, solc: built.solc, runtime_hash })
}
