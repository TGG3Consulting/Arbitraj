//! Файл: venues/bsc_dex/tristero/mod.rs
//! Что делает: решение 585 ч. 4 (группа 4, суд 23.12.2026) — Tristero: ордер Permit2 (PermitWitnessTransferFrom со
//! свидетелем SignedOrder) подписывается кошельком сделки и однократно публикуется в API; исполняет филлер Tristero
//! (не атомарно). Только биржа ↔ DEX: в граф, маршруты из нескольких пулов, бандлы и круги DEX ↔ DEX не входит (И3).
//! Режим маршрута — RouteMode::Tristero(Some(digest)). Исход решает цепь без ABI роутера: Permit2 nonceBitmap (nonce
//! подписи использован / нет) + переводы ERC20 кошелька в окне [отправка, deadline + tristero.settle_margin_s];
//! статус API — не источник истины (recovery.rs).
//! Официальные источники: docs.tristero.com (Get a spot swap quote — POST /v2/quotes; Submit an order — POST
//! /v2/orders {signature, domain, message}); типы EIP-712 — SDK tristero 0.4.2 (PyPI, permit2.py).
//! Кто вызывает: venue.rs (consider, prior, execute), resolve.rs (исход неизвестен), exec/trade.rs (подпись).
//! От чего зависит: wire.rs, client.rs, book.rs, market.rs, execute.rs, recovery.rs, settle.rs, ledger.rs.
//! Настройки: tristero.trading, tristero.base_url, tristero.contracts, tristero.quote_budget_ms,
//! tristero.max_lifetime_sec, tristero.settle_margin_s; секрет tristero.api_key (необязателен: «if required»).
mod book;
mod client;
pub(in crate::venues::bsc_dex) mod execute;
mod ledger;
pub(in crate::venues::bsc_dex) mod market;
pub(in crate::venues::bsc_dex) mod recovery;
mod settle;
#[cfg(test)]
#[path = "settle_tests.rs"]
mod settle_tests;
pub mod wire;
#[cfg(test)]
#[path = "wire_tests.rs"]
mod wire_tests;

pub(in crate::venues::bsc_dex) use book::Book;

use super::ctx::Ctx;
use alloy_primitives::{Address, B256};
use serde::{Deserialize, Serialize};

/// Подпись маршрута и карточки сделки.
pub const LABEL: &str = "Tristero";

/// Что делает: включён ли источник (tristero.trading; не задана — нет).
pub(in crate::venues::bsc_dex) fn enabled(ctx: &Ctx) -> bool {
    ctx.flag("tristero.trading").unwrap_or(false)
}

/// Закреплённые контракты: роутеры (spender подписи; адрес + keccak кода) и Permit2 (домен подписи).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::venues::bsc_dex) struct Config {
    pub routers: Vec<(Address, B256)>,
    pub permit2: Address,
    pub chain: u64,
}
impl Config {
    /// Что делает: читает tristero.contracts («router <адрес> <keccak>», ровно одна «permit2 <адрес>»).
    /// Возвращает: None — не задана, неверный формат, нет роутера или Permit2, у площадки нет сети.
    pub(in crate::venues::bsc_dex) fn read(ctx: &Ctx) -> Option<Self> {
        let rows = ctx.settings.list("tristero.contracts", ctx.at()).ok()?;
        let (mut routers, mut permit2) = (Vec::new(), None);
        for r in &rows {
            match r.split_whitespace().collect::<Vec<_>>().as_slice() {
                ["router", a, h] => routers.push((a.parse().ok()?, h.parse().ok()?)),
                ["permit2", a] if permit2.is_none() => permit2 = Some(a.parse::<Address>().ok()?),
                _ => return None,
            }
        }
        let permit2 = permit2.filter(|a| !a.is_zero())?;
        (!routers.is_empty()).then_some(Self { routers, permit2, chain: ctx.chain_id()? })
    }
    /// Что делает: keccak кода роутера из списка. Возвращает: None — адреса нет в tristero.contracts.
    pub(in crate::venues::bsc_dex) fn router(&self, a: Address) -> Option<B256> {
        self.routers.iter().find(|(x, _)| *x == a).map(|(_, h)| *h)
    }
}
