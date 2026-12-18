//! Файл: core/transfer_chain_fee.rs
//! Что делает: решение 253 (д) — проверка недостачи зачисления по блокчейну, отложенная до фактической комиссии из
//! статуса вывода (фоновая сверка хеша, transfer_chain_hash.rs); комиссии нет — по справочнику сетей, как раньше.
//! Перенесено из transfer_chain.rs без изменения текста (решение 516: размер файла).
//! Кто вызывает: transfer_chain.rs (finish — создаёт Later), transfer_chain_hash.rs (sender_hash).
//! От чего зависит: credit_shortfall.rs, transfer_tax.rs.
//! Настройки: через credit_shortfall.rs.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{Asset, Transfer};
use crate::gateway::contract::Venue;

use super::engine::Core;
use super::transfer_chain_hash::Check;

/// Решение 253 (д): что нужно отложенной проверке зачисления (credit_shortfall.rs).
pub(super) struct Later {
    pub(super) units: Option<super::settlement_unit::UnitRatio>,
    pub(super) asset: Asset,
    pub(super) net_from: String,
    pub(super) qty: Decimal,
    pub(super) credited: Transfer,
    pub(super) wallet: Arc<dyn Venue>,
}

/// Что делает: отложенная проверка зачисления с фактической комиссией из статуса вывода (решение 253 (д)); комиссии нет
/// (статус не получен) — как раньше, по справочнику сетей. Принимает: ядро, сверку, комиссию. Ошибок нет.
pub(super) async fn shortfall(core: &Core, c: &Check, sender: Option<&Transfer>) {
    if let Some(l) = &c.later {
        let (d, f, t) = (c.deal.as_str(), &c.from, &c.to);
        super::credit_shortfall::check(
            core,
            d,
            f,
            t,
            &l.asset,
            &l.net_from,
            sender
                .filter(|_| c.gw.use_net_withdrawal_budget())
                .map_or(l.qty, |s| s.amount),
            l.credited.amount,
            sender
                .and_then(|s| s.fee.as_ref())
                .or(c.created.fee.as_ref()),
            sender.map(|s| super::credit_shortfall::CreditProof {
                accepted_id: &c.created.venue_ref,
                sender: s,
                receiver: &l.credited,
                wallet: &l.wallet,
            }),
            l.units,
            // Решение 495: только перевод сделки (зачисление по блокчейну, transfers.rs go, chain = да).
            super::transfer_tax::Carry::Deal,
        )
        .await;
    }
}
