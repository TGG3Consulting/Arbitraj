//! Файл: venues/bsc_dex/check/hook_code.rs
//! Что делает: решение 617 (крючки) — что за код стоит за крючком пула V4 / Infinity: EXTCODEHASH крючка, реализация и
//! beacon из слотов EIP-1967 и хеш кода реализации. Снимок по (площадка, крючок) в памяти процесса; горячий путь читает его
//! без замка и без узла. Крючок-прокси — непустой слот реализации или beacon.
//! - факт пробы пула через исполнитель (exec/executor/pool_pass.rs Bound) держит этот отпечаток: в снимке другой — факт не
//!   действует, пул закрыт до новой пробы;
//! - сменился — запоминается время: влияние крючка (check/cycle.rs), измеренное раньше, не годится (quote/hook_code_gate.rs).
//!
//! Код по адресу без прокси не меняется (EIP-6780), поэтому важны слоты. Прокси со своим слотом (не EIP-1967) здесь не
//! узнаётся — его смену ловит только симуляция сделки перед отправкой.
//! Чтение — один eth_call на хеши (facts_disk::HASHER подменой кода) и пачка eth_getStorageAt; только фоном.
//! Кто вызывает: check/{hook_watch, pass_pool}.rs, exec/executor/pool_pass.rs, quote/{hook_code_gate, mod}.rs, тесты.
//! От чего зависит: check/facts_disk.rs (hashes_at), node/{rpc, call}.rs, pools/basin_conf.rs (impl_slot).
//! Настройки: dex.verify_batch [площадка] — адресов в одном запросе.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use alloy_primitives::{Address, B256, U256, keccak256};
use arc_swap::ArcSwap;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::{call, rpc};
use super::super::pools::basin_conf::impl_slot;
use super::super::quote::virtual_quoter;
use super::facts_disk;
use super::state::Checks;

alloy::sol! {
    /// OpenZeppelin IBeacon и события EIP-1967 (https://eips.ethereum.org/EIPS/eip-1967).
    interface IProxy {
        event Upgraded(address indexed implementation);
        event BeaconUpgraded(address indexed beacon);
        function implementation() external view returns (address);
    }
}

/// Отпечаток крючка.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ident {
    pub hook: Address,
    /// EXTCODEHASH крючка.
    pub code: B256,
    /// Реализация: слот EIP-1967 или implementation() beacon; 0 — не прокси (или beacon её не назвал).
    pub implementation: Address,
    /// Beacon из слота EIP-1967; 0 — нет.
    pub beacon: Address,
    /// EXTCODEHASH реализации; 0 — реализации нет.
    pub logic: B256,
}

impl Ident {
    /// Крючок — прокси EIP-1967. Ошибок нет.
    pub fn proxy(&self) -> bool {
        !self.implementation.is_zero() || !self.beacon.is_zero()
    }
}

/// Отпечаток в снимке и когда бот увидел его смену (None — не менялся за этот запуск).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub ident: Ident,
    pub changed: Option<DateTime<Utc>>,
}

/// Решение 617: привязка факта пула с крючком — площадка, отпечаток кода крючка на пробе и срок (два
/// hooks.recheck_interval_s от начала пробы, check/pass_pool.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    pub venue: &'static str,
    pub ident: Ident,
    pub until: Instant,
}

impl Bound {
    /// Срок факта вышел. Ошибок нет.
    pub fn old(&self) -> bool {
        Instant::now() >= self.until
    }

    /// Привязка действует: срок не вышел и у крючка в снимке тот же отпечаток. Ошибок нет.
    pub fn holds(&self) -> bool {
        !self.old() && get(self.venue, self.ident.hook).is_some_and(|s| s.ident == self.ident)
    }
}

type Snap = HashMap<(&'static str, Address), Seen>;
static SNAP: LazyLock<ArcSwap<Snap>> = LazyLock::new(|| ArcSwap::from_pointee(HashMap::new()));
static WRITE: Mutex<()> = Mutex::new(());

/// Отпечаток крючка из снимка (горячий путь, без замка). None — фон его ещё не прочитал. Ошибок нет.
pub fn get(venue: &'static str, hook: Address) -> Option<Seen> {
    SNAP.load().get(&(venue, hook)).copied()
}

/// Что нового дал прочитанный отпечаток.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Same,
    /// Крючок прочитан впервые за этот запуск.
    First,
    /// Сменился (прежний отпечаток).
    Changed(Ident),
}

/// Кладёт прочитанное в снимок. Ошибок нет.
pub fn note(venue: &'static str, now: Ident) -> News {
    let _g = WRITE.lock().unwrap_or_else(|p| p.into_inner());
    let was = get(venue, now.hook);
    if was.is_some_and(|s| s.ident == now) {
        return News::Same;
    }
    let mut next: Snap = (**SNAP.load()).clone();
    next.insert((venue, now.hook), Seen { ident: now, changed: was.map(|_| Utc::now()) });
    SNAP.store(Arc::new(next));
    was.map_or(News::First, |s| News::Changed(s.ident))
}

/// Событие обновления крючка: до чтения с узла его отпечаток не годен (хеш кода 0) — факты проб и замеры закрыты сразу,
/// даже если узел не ответит. Незнакомый крючок — ничего. Ошибок нет.
pub fn suspect(venue: &'static str, hook: Address) {
    if let Some(s) = get(venue, hook) {
        note(venue, Ident { code: B256::ZERO, ..s.ident });
    }
}

impl Checks {
    /// Проверки для котировки продажи пути «биржа → DEX» — монета ещё не куплена (quote/mod.rs priced_at): с ними
    /// quote/hook_code_gate.rs не берёт крючок-прокси. Ошибок нет.
    pub fn for_path_sale(mut self, on: bool) -> Checks {
        self.path_sale = on;
        self
    }

    /// Это котировка продажи пути. Ошибок нет.
    pub fn path_sale(&self) -> bool {
        self.path_sale
    }
}

/// Слот beacon EIP-1967: keccak256("eip1967.proxy.beacon") − 1. Ошибок нет.
pub fn beacon_slot() -> B256 {
    let h = U256::from_be_bytes(keccak256(b"eip1967.proxy.beacon").0);
    B256::from((h - U256::from(1u8)).to_be_bytes::<32>())
}

/// Читает отпечатки крючков с узла (фон). Принимает: окружение, адреса без повторов, блок («latest» или номер в hex). Возвращает: по одному на адрес, в том
/// же порядке. Ошибки: dex.verify_batch не задана, узел — тогда не прочитан никто (снимок прежний).
pub async fn read(ctx: &Ctx, hooks: &[Address], block: &str) -> GatewayResult<Vec<Ident>> {
    let at = virtual_quoter::address();
    let code = facts_disk::hashes_at(ctx, at, hooks, block).await?;
    let size = (ctx.int("dex.verify_batch")? as usize / 2).max(1);
    let mut out = Vec::with_capacity(hooks.len());
    for part in hooks.chunks(size) {
        let reqs: Vec<(&str, Value)> = part
            .iter()
            .flat_map(|h| [impl_slot(), beacon_slot()].map(|s| ("eth_getStorageAt", json!([h, s, block]))))
            .collect();
        let mut words = Vec::with_capacity(reqs.len());
        for r in rpc::batch(ctx, &reqs).await? {
            let raw = r?;
            let w: B256 = serde_json::from_str(raw.get())
                .map_err(|e| ctx.err(ErrorCode::BadResponse, format!("eth_getStorageAt: не слово: {e}")))?;
            words.push(Address::from_word(w));
        }
        out.extend(part.iter().zip(words.chunks(2)).map(|(h, w)| Ident {
            hook: *h,
            code: code.get(h).copied().unwrap_or_default(),
            implementation: w[0],
            beacon: w[1],
            logic: B256::ZERO,
        }));
    }
    for i in out.iter_mut().filter(|i| i.implementation.is_zero() && !i.beacon.is_zero()) {
        i.implementation = match call::view(ctx, i.beacon, &IProxy::implementationCall {}, block).await {
            Ok(a) => a,
            // Beacon не отвечает по ABI или откатился — свойство крючка (он всё равно прокси), не сбой чтения.
            Err(e) if matches!(e.code, ErrorCode::SwapReverted | ErrorCode::BadResponse) => Address::ZERO,
            Err(e) => return Err(e),
        };
    }
    let mut logic: Vec<Address> = out.iter().map(|i| i.implementation).filter(|a| !a.is_zero()).collect();
    logic.sort();
    logic.dedup();
    let logic = facts_disk::hashes_at(ctx, at, &logic, block).await?;
    for i in &mut out {
        i.logic = logic.get(&i.implementation).copied().unwrap_or_default();
    }
    Ok(out)
}
