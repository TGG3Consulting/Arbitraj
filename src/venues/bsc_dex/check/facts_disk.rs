//! Файл: venues/bsc_dex/check/facts_disk.rs
//! Что делает: решение 583 (часть A; суд Б1–Б4, Н1, Н2, Н13) — формат факта пробы пула на диске и его тождество.
//! Строка venue_state (storage/venue_state.rs): вид `pool_facts`, id — PoolRef JSON, тело — Fact JSON с номером формата `v`
//! (другой `v` или битая строка — факт не поднимается). Итог пробы ТОЧНО во входах вердикта монеты (taxes.rs,
//! pool_taxes.rs): Ok — газ обмена и разрешений, газ обёртки (wrap_gas Ok), налоги пула или None (zero), одна акция,
//! причина «налог продажи не измерен» (miss); Gone — откат («не прошла») или «налоги пула не измерены» (решение 280), текст.
//! Газ перевода токена — вид `token_gas` (id — адрес, тело — TokenGas). Сверка с квотером и крючки не хранятся (И2).
//! Тождество (Н1): DEX, вид, сеть; хэши кода контрактов ВИДА (`contracts`): свой контракт пула; V4/Infinity — менеджер и
//! крючок ключа; синглтон без ключа (мост Bancor, pools/bancor_legacy_bridge.rs) — оба конвертера; Member/Multi — общий
//! контракт; монета пула (решение 631: у вселенной «монета» — token0, у рынка — монета биржи; газ и налоги другой стороны не
//! берутся); путь пробы — Universal Router, Permit2, исполнитель кошелька и его версия; номер плана пробы PLAN. Не совпало —
//! факт не берётся, пул — ярус 0 пробы (check/probe_want.rs).
//! Хэши (Н2): EXTCODEHASH различных адресов одним eth_call с подменой кода (stateOverride, как check/simulate.rs) на адресе
//! кошелька «пробы»; частями по dex.verify_batch; запросы — в классе очереди вызывающего (Check).
//! Кто вызывает: check/facts_restore.rs, check/facts_writer.rs, check/facts_use.rs.
//! От чего зависит: node/rpc.rs, wallet/signer.rs, ctx_wallet.rs (exec_info), pools/registry.rs, check/state.rs.
//! Настройки: dex.verify_batch, dex.evm_chain_id [площадка]; dex.universal_router, dex.permit2 [DEX].

use std::collections::BTreeMap;

use alloy_primitives::{Address, B256, Bytes};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::pools::registry::Entry;
use super::state::PoolTaxes;

/// Вид строки фактов пула.
pub const KIND: &str = "pool_facts";
/// Вид строки газа перевода токена.
pub const GAS_KIND: &str = "token_gas";
/// Номер формата тела.
pub const FORMAT: u32 = 1;
/// Версия плана пробы: поднимать при правке exec/* и check/probe* (суд Н1 рев. 1) — старые факты тогда не берутся.
pub const PLAN: u32 = 1;

/// Код, который для каждого 32-байтного слова calldata (адрес) кладёт EXTCODEHASH в память и возвращает всё:
/// PUSH1 0; loop: JUMPDEST DUP1 CALLDATASIZE GT ISZERO PUSH1 end JUMPI DUP1 CALLDATALOAD EXTCODEHASH DUP2 MSTORE
/// PUSH1 32 ADD PUSH1 loop JUMP; end: JUMPDEST PUSH1 0 RETURN (EVM, опкоды — ethereum.org/developers/docs/evm/opcodes).
pub const HASHER: &str = "0x60005b8036111560155780353f81526020016002565b6000f3";

/// Налоги пула (как state::PoolTaxes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Taxes {
    pub one_share_only: bool,
    pub buy_pct: Decimal,
    pub sell_pct: Option<Decimal>,
    pub transfer_pct: Decimal,
}

impl Taxes {
    /// Из налогов памяти. Ошибок нет.
    pub fn of(t: &PoolTaxes) -> Taxes {
        Taxes { one_share_only: t.one_share_only, buy_pct: t.buy_pct, sell_pct: t.sell_pct, transfer_pct: t.transfer_pct }
    }

    /// В налоги памяти. Ошибок нет.
    pub fn to_mem(&self) -> PoolTaxes {
        PoolTaxes { one_share_only: self.one_share_only, buy_pct: self.buy_pct, sell_pct: self.sell_pct, transfer_pct: self.transfer_pct }
    }
}

/// Итог пробы пула — входы вердикта монеты.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Out {
    Ok {
        gas_buy: u64,
        gas_approve_buy: u64,
        gas_sell: Option<u64>,
        gas_approve_sell: Option<u64>,
        wrap: Option<(u64, u64)>,
        /// None — делить не на что (zero).
        taxes: Option<Taxes>,
        /// Проба одной акции (single).
        single: bool,
        /// Налог продажи не измерен: (откатилась ли продажа, причина) — pool_taxes::miss.
        miss: Option<(bool, String)>,
    },
    /// unmeasured = true — «налоги пула не измерены» (решение 280), иначе откат пробы (failed).
    Gone { unmeasured: bool, text: String },
}

/// Тождество факта (см. шапку).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Ident {
    pub dex: String,
    pub kind: String,
    pub chain: Option<u64>,
    pub router: Option<Address>,
    pub permit2: Option<Address>,
    pub executor: Option<Address>,
    pub version: Option<String>,
    pub plan: u32,
    /// Монета пула, чьи покупка и продажа пробовались.
    #[serde(default)]
    pub coin: Option<Address>,
    /// Адрес → хэш кода (контракты вида и пути пробы).
    pub hashes: BTreeMap<Address, B256>,
}

/// Факт пробы пула.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub v: u32,
    pub at: DateTime<Utc>,
    pub block: u64,
    pub id: Ident,
    pub out: Out,
}

/// Газ перевода токена.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenGas {
    pub v: u32,
    pub at: DateTime<Utc>,
    pub gas: u64,
}

/// Контракты вида пула (см. шапку). Ошибок нет.
pub fn contracts(e: &Entry) -> Vec<Address> {
    let mut out = match &e.pool.reference {
        PoolRef::Contract(a) => vec![*a],
        PoolRef::Member { contract, .. } | PoolRef::Multi { contract, .. } => vec![*contract],
        PoolRef::Singleton { manager, id } => match e.key.as_ref() {
            Some(k) => vec![*manager, k.hooks()],
            None => vec![*manager, Address::from_word(*id)],
        },
    };
    out.retain(|a| !a.is_zero());
    out
}

/// Тождество пула сейчас — без хэшей (их ставит писатель или подъём, hashes). Ошибок нет.
pub fn ident(ctx: &Ctx, e: &Entry) -> Ident {
    let id = e.family.id;
    let (executor, version) = match ctx.exec_info() {
        Some((x, v)) => (Some(x), v.map(|v| v.label().to_string())),
        None => (None, None),
    };
    Ident {
        dex: id.to_string(),
        kind: format!("{:?}", e.family.kind),
        chain: ctx.int("dex.evm_chain_id").ok(),
        router: ctx.dex_addr("dex.universal_router", id).ok(),
        permit2: ctx.dex_addr("dex.permit2", id).ok(),
        executor,
        version,
        plan: PLAN,
        coin: Some(e.coin),
        hashes: BTreeMap::new(),
    }
}

/// Адреса, чьи хэши входят в тождество: контракты вида и путь пробы. Ошибок нет.
pub fn hashed(e: &Entry, id: &Ident) -> Vec<Address> {
    let mut out = contracts(e);
    out.extend([id.router, id.permit2, id.executor].into_iter().flatten());
    out.sort();
    out.dedup();
    out
}

/// EXTCODEHASH адресов: один eth_call с подменой кода на часть (dex.verify_batch адресов). Принимает: окружение,
/// адреса. Возвращает: адрес → хэш. Ошибки: настройка, ключ кошелька «пробы», узел, не тот размер ответа.
pub async fn hashes(ctx: &Ctx, list: &[Address]) -> GatewayResult<BTreeMap<Address, B256>> {
    if list.is_empty() {
        return Ok(BTreeMap::new());
    }
    hashes_at(ctx, super::super::wallet::signer::address(ctx)?, list, "latest").await
}

/// То же с подменой кода на адресе `at` и на блоке (решение 617: check/hook_code.rs — без ключа). Ошибки: как hashes, кроме ключа.
pub async fn hashes_at(ctx: &Ctx, at: Address, list: &[Address], block: &str) -> GatewayResult<BTreeMap<Address, B256>> {
    let size = ctx.int("dex.verify_batch")? as usize;
    let mut out = BTreeMap::new();
    for part in list.chunks(size.max(1)) {
        let call = json!({ "to": at, "input": Bytes::from(calldata(part)) });
        let over = json!({ (at.to_string()): { "code": HASHER } });
        let got: Bytes = super::super::node::rpc::call(ctx, "eth_call", json!([call, block, over])).await?;
        let Some(words) = decode(part.len(), &got) else {
            let why = format!("EXTCODEHASH: ответ {} байт на {} адресов", got.len(), part.len());
            return Err(ctx.err(crate::gateway::errors::ErrorCode::BadResponse, why));
        };
        out.extend(part.iter().copied().zip(words));
    }
    Ok(out)
}

/// Вход HASHER: адреса словами по 32 байта. Ошибок нет.
pub fn calldata(list: &[Address]) -> Vec<u8> {
    list.iter().flat_map(|a| a.into_word().0).collect()
}

/// Ответ HASHER: по слову на адрес; длина не та — None. Принимает: число адресов, ответ. Ошибок нет.
pub fn decode(n: usize, got: &[u8]) -> Option<Vec<B256>> {
    (got.len() == n * 32).then(|| got.chunks(32).map(B256::from_slice).collect())
}
