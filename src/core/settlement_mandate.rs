//! Файл: core/settlement_mandate.rs.
//! Что делает: поручение денежного круга (записывается в план сделки под settlement_cycle::FIELD) — условия допуска
//! сделки, независимые от будущего состояния книги (вынесено из settlement_cycle.rs; путь settlement_cycle::Mandate
//! сохранён реэкспортом).
//! Кто вызывает: settlement_run.rs (begin, follow), settlement_cycle.rs, settlement_resume.rs, settlement_stuck.rs.
//! От чего зависит: settlement_market.rs, settlement_accounts.rs, settlement_state.rs (Leg, Plan).
//! Настройки: нет.
use super::{
    settlement_market::Market,
    settlement_state::{Leg, Plan},
    types::{DexAccountId, Direction},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Пользовательская запись сделки содержит условия допуска, независимо от будущего состояния книги.
#[derive(Clone, Serialize, Deserialize)]
pub struct Mandate {
    pub target_cex: String,
    pub target_dex: String,
    pub accounts: super::settlement_accounts::Binding,
    pub market: Market,
    pub direction: Direction,
    pub wallet: DexAccountId,
    pub qty: Decimal,
    pub buy_limit: Decimal,
    pub sell_limit: Decimal,
    pub quote_cap: Decimal,
    pub leg: Leg,
}

impl Mandate {
    pub fn plan(&self, id: &str, leg: Leg) -> Plan {
        Plan {
            deal: id.into(),
            direction: self.direction.clone(),
            cex: self.market.cex.clone(),
            wallet: self.wallet.clone(),
            leg,
        }
    }
}
