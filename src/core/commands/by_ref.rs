//! Файл: core/commands/by_ref.rs
//! Что делает: к какой сделке относится ручная кнопка — для отказа «выясняется после перезапуска» (аудит 3A А1, аудит 4 N4).
//! Вынесено из core/commands.rs дословно (решение 588, размер файла).
//! Кто вызывает: core/commands.rs (run_command).
//! От чего зависит: restart_resolve.rs, dex_account.rs, engine.rs. Настройки: нет.

use crate::core::engine::{Core, lk};
use crate::core::types::ManualAction;

/// Сделка, к которой относится ручная кнопка (для отказа «выясняется после перезапуска»). Принимает: действие.
/// Возвращает: id сделки или None. Ошибок нет.
pub(super) fn deal_of(a: &ManualAction) -> Option<&str> {
    match a {
        ManualAction::SellHalted { deal_id, .. }
        | ManualAction::SellHaltedReturn { deal_id, .. }
        | ManualAction::SoldManually { deal_id, .. }
        | ManualAction::PartialSell { deal_id }
        | ManualAction::PartialTake { deal_id }
        | ManualAction::ClosedTake { deal_id }
        | ManualAction::UsdtRetry { deal_id, .. }
        | ManualAction::UsdtReturnedManually { deal_id, .. } => Some(deal_id),
        ManualAction::GasConfirm { deal, .. } | ManualAction::GasConfirmNo { deal, .. } => {
            Some(deal)
        }
        ManualAction::QuotedSale { record, .. } => Some(record),
        _ => None,
    }
}

impl Core {
    /// Что делает: аудит 4 N4 — кнопка по алерту (SellNow, SellNowReturn, TakeOver, CheckWithdrawalBalance) ведёт к
    /// сделке, которая выясняется после перезапуска, или кнопка по кошельку (SellBalance, ReleaseWalletQueue) — к
    /// кошельку такой сделки. Принимает: действие. Возвращает: текст отказа или None. Ошибок нет.
    pub(super) fn resolving_by_ref(&self, a: &ManualAction) -> Option<String> {
        let now = crate::core::restart_resolve::now_all();
        if now.is_empty() {
            return None;
        }
        match a {
            ManualAction::SellNow { alert_id, .. }
            | ManualAction::SellNowReturn { alert_id, .. }
            | ManualAction::TakeOver { alert_id }
            | ManualAction::CheckWithdrawalBalance { alert_id } => {
                // Аудит 5 N4: алерт не найден — мог относиться к сделке в выяснении: отказ «выясняется».
                match lk(&self.inner.alerts).get(alert_id).map(|(a, _)| a.deal_id.clone()) {
                    Some(deal) => crate::core::restart_resolve::blocked(&deal),
                    None => Some(format!(
                        "алерт {alert_id} не найден, а сделки выясняются после перезапуска ({}) — дождитесь сводки",
                        now.join(", ")
                    )),
                }
            }
            ManualAction::SellBalance { account, .. } => now.iter().find_map(|d| {
                let acc = crate::core::dex_account::of_deal(self, d).ok().flatten()?;
                (acc.0 == *account).then(|| crate::core::restart_resolve::blocked(d)).flatten()
            }),
            ManualAction::ReleaseWalletQueue { wallet: Some(w), .. } => now.iter().find_map(|d| {
                let acc = crate::core::dex_account::of_deal(self, d).ok().flatten()?;
                (acc.0 == *w).then(|| crate::core::restart_resolve::blocked(d)).flatten()
            }),
            // Аудит 5 N4: очередь без кошелька — площадка; сделка в выяснении на этой площадке — отказ.
            ManualAction::ReleaseWalletQueue { venue, wallet: None, .. } => now.iter().find_map(|d| {
                let on = lk(&self.inner.deals).get(d).is_some_and(|x| x.at.0 == *venue);
                on.then(|| crate::core::restart_resolve::blocked(d)).flatten()
            }),
            _ => None,
        }
    }
}
