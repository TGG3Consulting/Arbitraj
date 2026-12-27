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
//! Хэши кода (Н2) — check/facts_hashes.rs (вынесено, решение 631; имена доступны и отсюда).
//! Кто вызывает: check/facts_restore.rs, check/facts_writer.rs, check/facts_use.rs.
//! От чего зависит: check/facts_hashes.rs, ctx_wallet.rs (exec_info), pools/registry.rs, check/state.rs.
//! Настройки: dex.evm_chain_id [площадка]; dex.universal_router, dex.permit2 [DEX].

use std::collections::BTreeMap;

use alloy_primitives::{Address, B256};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::pools::family_variant::Variant;
use super::super::pools::registry::Entry;
use super::state::PoolTaxes;

pub use super::facts_hashes::{HASHER, calldata, decode, hashes, hashes_at};

/// Вид строки фактов пула.
pub const KIND: &str = "pool_facts";
/// Вид строки газа перевода токена.
pub const GAS_KIND: &str = "token_gas";
/// Номер формата тела.
pub const FORMAT: u32 = 1;
/// Версия плана пробы: поднимать при правке exec/* и check/probe* (суд Н1 рев. 1) — старые факты тогда не берутся.
pub const PLAN: u32 = 1;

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
    // Решение 707: у EtherVista и Ring с модулем путь пробы другой — факт прежнего вида не берётся.
    let module = matches!(e.family.variant, Variant::EtherVista | Variant::RingFew) && e.family.executor_kind.is_some();
    Ident {
        dex: id.to_string(),
        kind: format!("{:?}{}", e.family.kind, if module { "+модуль" } else { "" }),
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
