//! Файл: venues/bsc_dex/tristero/mod.rs
//! Что делает: решение 585 ч. 4 (группа 4, суд 23.12.2026) — Tristero V3: ордер Permit2 (PermitWitnessTransferFrom со
//! свидетелем SignedOrder) подписывается кошельком сделки и однократно публикуется в API; исполняет филлер Tristero
//! (не атомарно с нами, но списание и выплата — в одной его транзакции). Только продажа биржа ↔ DEX: в граф, маршруты из
//! нескольких пулов, бандлы и круги DEX ↔ DEX не входит (И3). Режим маршрута — RouteMode::Tristero(Some(digest)).
//! Подпись закрыта, пока запись роутера и чужого исполнения в сети не принята (accepted.rs) — причина на экране кошелька.
//! Исход решает цепь: транзакция, погасившая nonce ордера, и выплата только в ней (chain.rs, settle.rs, recovery.rs).
//! Прежний ордер сделки проверяется до любого нового маршрута и после перезапуска (prior.rs).
//! Официальные источники: SDK npm tristero 3.0.0-beta.4 (издатель dnagy@tristero.com; dist/permit2.js, dist/v3/*.js);
//! роутер V3 — Sourcify 8453 0x3341…b3A1 exact_match (src/Router.sol, src/libraries/TristeroLib.sol).
//! Кто вызывает: ext_source/{mod, trade}.rs (consider, prior, pending, spare, order, resolve), api/wallets_sources.rs.
//! От чего зависит: accepted, wire, client, book, market, check, execute, prior, chain, settle, recovery, ledger;
//! storage/tristero_orders.rs. Настройки: tristero.trading, tristero.base_url, tristero.contracts,
//! tristero.quote_budget_ms, tristero.min_validity_ms, tristero.max_lifetime_sec, tristero.settle_margin_s;
//! risk.outcome_poll_s, risk.outcome_max_s; секрет tristero.api_key (необязателен).
mod accepted;
#[cfg(test)]
#[path = "accepted_tests.rs"]
mod accepted_tests;
mod book;
#[cfg(test)]
#[path = "broken_tests.rs"]
mod broken_tests;
mod chain;
mod check;
mod client;
pub(in crate::venues::bsc_dex) mod execute;
#[cfg(test)]
#[path = "fills_tests.rs"]
mod fills_tests;
mod ledger;
pub(in crate::venues::bsc_dex) mod market;
pub(in crate::venues::bsc_dex) mod prior;
#[cfg(test)]
#[path = "prior_tests.rs"]
mod prior_tests;
pub(in crate::venues::bsc_dex) mod recovery;
mod settle;
#[cfg(test)]
#[path = "settle_tests.rs"]
mod settle_tests;
pub mod wire;

pub(crate) use accepted::state;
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
