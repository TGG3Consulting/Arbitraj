//! Файл: core/types/control/balance_recovery.rs
//! Что делает: состояние алерта «не подтверждён доступный остаток после отказа вывода» (StuckAlert.balance_recovery):
//! показан ли он человеку, начат ли перевод с фонда. Вынесено из types/control.rs дословно (решение 588, размер файла).
//! Кто вызывает: core/types/control.rs (StuckAlert), core/withdraw_recovery.rs и withdraw_recovery/, core/manual.rs, core/reconcile_confirm.rs.
//! От чего зависит: serde. Настройки: нет.

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct BalanceRecovery {
    pub announced: bool,
    pub funding_move_started: bool,
}

impl<'de> Deserialize<'de> for BalanceRecovery {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Current { announced: bool, funding_move_started: bool },
            PreviouslyVisible(bool),
        }
        let (announced, funding_move_started) = match Stored::deserialize(de)? {
            Stored::Current { announced, funding_move_started } => (announced, funding_move_started),
            Stored::PreviouslyVisible(funding_move_started) => (true, funding_move_started),
        };
        Ok(Self { announced, funding_move_started })
    }
}

impl BalanceRecovery {
    pub(crate) fn announce(&mut self) -> bool {
        if self.announced {
            return false;
        }
        self.announced = true;
        true
    }
}
