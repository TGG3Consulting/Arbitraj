//! Файл: venues/bsc_dex/quote/pool_role.rs
//! Что делает: решение 750 — роль пула в пути сделки. Сторона пула (Buy / Sell) — по его записи в реестре, а запись «монета —
//! промежуточная» бывает перевёрнутой (монета сделки — встречный токен: обе монеты в подписке и в списке промежуточных,
//! pools/market_mids.rs). Пороги входа относятся к сделке, поэтому решает роль, а не вид записи:
//! - Coin — пул шага монеты сделки: налог сверяется с порогом стороны пула и, если она другая, ещё и стороны сделки (порог
//!   покупки не ослабевает); у продажи купленного (решение 247, п. В) порогов входа нет;
//! - Inner — прочий пул пути: его налог в цену не входит (pool_tax.rs coin_keep) — порог налога и у продажи купленного остаётся;
//!   порог влияния крючка (оно в цене) у неё снят на стороне Sell, как до решения 750;
//! - Whole — вызывающий считает стороной сделки (один пул, круги): как до решения 750.
//!
//! Там же recheck — какие монеты перепроверить после отката продажи «мало на выходе».
//! Кто вызывает: quote/{select, select_static, select_gate, hook_code_gate, usable_reuse, pool_tax, graph_legs, via_pools, breaks,
//! verify_decide}.rs, exec/{live, live_hops, ur_remeasure}.rs, exec/executor/trade.rs.
//! От чего зависит: gateway/exit_scope.rs, pools/registry.rs (Entry). Настройки: нет.

use alloy_primitives::Address;

use crate::core::types::Side;
use crate::gateway::exit_scope;

use super::super::pools::registry::Entry;

/// Роль пула в сделке (см. шапку).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Whole,
    /// Пул шага монеты сделки; сторона — всей сделки.
    Coin(Side),
    Inner,
}

/// Ключ короба допусков (quote/usable_reuse.rs). Ошибок нет.
impl std::hash::Hash for Role {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let n: u8 = match self {
            Role::Whole => 0,
            Role::Coin(Side::Buy) => 1,
            Role::Coin(Side::Sell) => 2,
            Role::Inner => 3,
        };
        n.hash(state);
    }
}

impl Role {
    /// Роль пула `e` в пути сделки монетой `coin` стороны `trade`. Токены в пути не повторяются: пул с монетой сделки — её шаг.
    /// Ошибок нет.
    pub fn of(e: &Entry, coin: Address, trade: Side) -> Role {
        if e.coin == coin || e.usdt == coin { Role::Coin(trade) } else { Role::Inner }
    }

    /// Порог налога входа не применяется: продажа купленного, шаг её монеты. Принимает: сторону пула. Ошибок нет.
    pub fn tax_free(self, side: Side) -> bool {
        let own = match self {
            Role::Whole => side,
            Role::Coin(trade) => trade,
            Role::Inner => return false,
        };
        own == Side::Sell && exit_scope::is_exit()
    }

    /// Пороги входа крючка не применяются. Принимает: сторону пула. Ошибок нет.
    pub fn hook_free(self, side: Side) -> bool {
        let own = if let Role::Coin(trade) = self { trade } else { side };
        own == Side::Sell && exit_scope::is_exit()
    }
}

/// Монеты в перепроверку налогов после отката продажи `coin` «мало на выходе»: она сама и монеты тех пулов маршрута, где она —
/// встречный токен (проба берёт пулы по монете записи, check/probe_pools.rs, — такой пул иначе не перемерился бы). Ошибок нет.
pub fn recheck<'a>(coin: Address, entries: impl IntoIterator<Item = &'a Entry>) -> Vec<Address> {
    let mut out = vec![coin];
    for e in entries {
        if e.usdt == coin && !out.contains(&e.coin) {
            out.push(e.coin);
        }
    }
    out
}
