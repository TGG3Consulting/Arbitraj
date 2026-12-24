//! Файл: venues/bsc_dex/exec/executor/live_vault.rs
//! Что делает: решение 617 — привязка класса 23 (BALANCER_V3) записей приёмки, снятых до паузы хранилища, к его коду:
//! vault.json папки записи — адрес хранилища и keccak256 его кода на блоке записи (scripts/record_bv3_vault.py, два узла). Шаг
//! допущен, только если dex.vault этой DEX — тот же адрес и код по нему в сети — тот же. Паузу снимут с другим хранилищем
//! (адрес или код) — класс закрыт сам, пока нет новой записи. VaultExtension и VaultAdmin — неизменяемые поля кода хранилища.
//! Записи без vault.json (v5, v4, BSC) — как были, без привязки.
//! Код читает только фон (warm — exec/native_warm.rs); код по адресу не меняется (EIP-6780), поэтому совпавший годен до
//! конца процесса. Паузу бот читает сам, каждым чтением пула (pools/load_balancer_v3.rs decode).
//! Кто вызывает: exec/executor/pool_gate.rs (ok, why), exec/native_warm.rs (warm, unread, checked).
//! От чего зависит: ctx.rs, ctx_chain.rs (chain_id), node/rpc.rs, pools/families.rs, serde_json.
//! Настройки: dex.vault [DEX вида balancer_v3] — только чтение.

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use alloy_primitives::{Address, B256, Bytes, keccak256};
use arc_swap::ArcSwap;
use serde::Deserialize;
use serde_json::json;

use super::super::super::ctx::Ctx;
use super::super::super::pools::families::{self, Proto};
use super::code::Version;

/// Привязка записи (поля vault.json).
#[derive(Debug, Clone, Deserialize)]
pub struct Bind {
    #[serde(skip)]
    pub version: Option<Version>,
    pub chain_id: u64,
    pub vault: Address,
    pub keccak256: B256,
}

macro_rules! vault {
    ($v:expr, $d:literal) => {
        ($v, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/", $d, "/vault.json")))
    };
}

/// Привязки вшитых записей live_record.rs с принятым классом 23.
const SOURCES: [(Version, &str); 4] = [
    vault!(Version::V7, "executor_v7_ethereum_live_2026-11-05"),
    vault!(Version::V7, "executor_v7_base_live_2026-12-01"),
    vault!(Version::V7, "executor_v7_arbitrum_live_2026-12-01"),
    vault!(Version::V6, "executor_v6_arbitrum_live_2026-12-01"),
];

/// Разобранные привязки (один раз за запуск). Ошибок нет: неразобранная — с нулевыми полями, ни с чем не совпадёт.
pub fn all() -> &'static [Bind] {
    static ALL: OnceLock<Vec<Bind>> = OnceLock::new();
    ALL.get_or_init(|| {
        let none = Bind { version: None, chain_id: 0, vault: Address::ZERO, keccak256: B256::ZERO };
        SOURCES.iter().map(|(v, t)| Bind { version: Some(*v), ..serde_json::from_str(t).unwrap_or(none.clone()) }).collect()
    })
}

/// Привязка пары (версия, сеть). None — запись без привязки. Ошибок нет.
fn bind(v: Version, chain: Option<u64>) -> Option<&'static Bind> {
    all().iter().find(|b| b.version == Some(v) && Some(b.chain_id) == chain)
}

/// Прочитанный код: (сеть, адрес) → keccak256. Снимок: горячий путь (ok) — без замка.
static SEEN: LazyLock<ArcSwap<HashMap<(u64, Address), B256>>> = LazyLock::new(Default::default);

fn code(b: &Bind) -> Option<B256> {
    SEEN.load().get(&(b.chain_id, b.vault)).copied()
}

/// Допуск шага BALANCER_V3 DEX `id` по привязке (память, без узла). Ошибок нет.
pub fn ok(ctx: &Ctx, id: &str, v: Version, chain: Option<u64>) -> bool {
    bind(v, chain).is_none_or(|b| ctx.dex_addr("dex.vault", id).is_ok_and(|a| a == b.vault) && code(b) == Some(b.keccak256))
}

/// Причина отказа по привязке. None — допущен. Ошибок нет.
pub fn why(ctx: &Ctx, id: &str, v: Version, chain: Option<u64>) -> Option<String> {
    let b = bind(v, chain).filter(|_| !ok(ctx, id, v, chain))?;
    let now = match code(b) {
        None => "код хранилища ещё не прочитан (фоновая сверка)".into(),
        Some(c) if c != b.keccak256 => format!("код хранилища {c} — не тот, что в записи ({})", b.keccak256),
        Some(_) => format!("dex.vault — не хранилище записи {:#x}", b.vault),
    };
    Some(format!("Balancer V3 у исполнителя {}: {now}", v.label()))
}

/// DEX вида balancer_v3 своей площадки, чьё хранилище — из привязки её сети. Ошибок нет.
fn dexes(ctx: &Ctx) -> Vec<(&'static str, &'static Bind)> {
    let chain = ctx.chain_id();
    let Some(b) = all().iter().find(|b| Some(b.chain_id) == chain) else { return Vec::new() };
    let mine = families::all(ctx).into_iter().filter(|f| f.proto == Proto::BalancerV3);
    mine.filter(|f| ctx.dex_addr("dex.vault", f.id).is_ok_and(|a| a == b.vault)).map(|f| (f.id, b)).collect()
}

/// Есть непрочитанное хранилище. Ошибок нет.
pub fn unread(ctx: &Ctx) -> bool {
    dexes(ctx).iter().any(|(_, b)| code(b) != Some(b.keccak256))
}

/// DEX, чьё хранилище сверено: (id, адрес) — для «Перепроверить» (exec/native_warm.rs). Ошибок нет.
pub fn checked(ctx: &Ctx) -> Vec<(String, String)> {
    let done = dexes(ctx).into_iter().filter(|(_, b)| code(b) == Some(b.keccak256));
    done.map(|(id, b)| (id.to_string(), format!("vault {:#x}", b.vault))).collect()
}

/// Фоновая сверка кода хранилища. Возвращает: нужен ли повтор (узел не ответил). Ошибок нет.
pub async fn warm(ctx: &Ctx) -> bool {
    let Some((_, b)) = dexes(ctx).into_iter().find(|(_, b)| code(b) != Some(b.keccak256)) else {
        return false;
    };
    let read: Result<Bytes, _> = super::super::super::node::rpc::call(ctx, "eth_getCode", json!([b.vault, "latest"])).await;
    let Ok(raw) = read else {
        return true;
    };
    let hash = keccak256(&raw);
    SEEN.rcu(|m| {
        let mut next = (**m).clone();
        next.insert((b.chain_id, b.vault), hash);
        next
    });
    false
}
