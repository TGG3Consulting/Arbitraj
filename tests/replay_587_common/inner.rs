//! Файл: tests/replay_587_common/inner.rs
//! Что делает: решение 633 — счета биржи, на которой депозит приходит на «Фонд (Funding)», а торговля идёт на «Споте» (как у BingX
//! с venue.deposit_to_spot): остатки USDT и переводы между ними; и перевод по записи для Replay.
//! Кто вызывает: tests/replay_587_common/mod.rs, tests/core_restart_seams_633.rs. От чего зависит: arb::core::types, arb::gateway.

use std::sync::Mutex;

use arb::core::types::*;
use arb::gateway::contract::AccountRole;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use rust_decimal::Decimal;

use super::Replay;

#[derive(Default)]
pub struct Inner {
    /// Счёт зачисления и торговый.
    pub fund: Mutex<Decimal>,
    pub spot: Mutex<Decimal>,
    /// Приход, которого первый ответ о балансах ещё не показал.
    pub late: Mutex<Decimal>,
    /// Что переложено со счёта зачисления на торговый.
    pub shifted: Mutex<Vec<Decimal>>,
}

/// Роли счетов — как у адаптера BingX.
pub fn role(account: &str) -> AccountRole {
    match account {
        "Спот" => AccountRole::Trading,
        "Фонд (Funding)" => AccountRole::ToTrading,
        _ => AccountRole::Other,
    }
}

impl Inner {
    pub fn new(fund: Decimal, spot: Decimal) -> Self {
        Self { fund: fund.into(), spot: spot.into(), ..Self::default() }
    }

    pub fn accounts(&self, at: &VenueId) -> Vec<AccountBalances> {
        let row = |account: &str, free: Decimal| AccountBalances {
            account: account.into(),
            balances: vec![Balance { venue: at.clone(), asset: "USDT".into(), free, locked: Decimal::ZERO }],
            error: None,
            note: None,
        };
        let mut fund = self.fund.lock().unwrap();
        let now = vec![row("Спот", *self.spot.lock().unwrap()), row("Фонд (Funding)", *fund)];
        *fund += std::mem::take(&mut *self.late.lock().unwrap());
        now
    }

    /// Перевод на торговый: не хватает — отказ биржи.
    pub fn shift(&self, at: &VenueId, amount: Decimal) -> GatewayResult<Option<String>> {
        let mut fund = self.fund.lock().unwrap();
        if *fund < amount {
            return Err(GatewayError::new(ErrorCode::InsufficientBalance, Some(at.clone()), "мало средств"));
        }
        *fund -= amount;
        *self.spot.lock().unwrap() += amount;
        self.shifted.lock().unwrap().push(amount);
        Ok(Some(format!("{amount} USDT переведено на спот")))
    }
}

impl Replay {
    /// Перевод площадки по записи.
    pub(super) fn transfer(&self, asset: &Asset, amount: Decimal, status: TransferStatus) -> GatewayResult<Transfer> {
        let Some(m) = &self.tape.moved else {
            return self.none("перевод");
        };
        Ok(Transfer {
            venue: self.id.clone(),
            asset: asset.clone(),
            network: "BEP20".into(),
            amount,
            status,
            venue_ref: "w587".into(),
            tx_hash: (status != TransferStatus::Pending).then(|| m.hash.clone()),
            fee: None,
            updated_at: chrono::Utc::now(),
        })
    }
}
