//! Файл: core/cash_transfer/proof.rs
//! Что делает: зачисление найденного вывода USDT у получателя по хешу (решение 613; вынесено из find.rs). У биржи — запись
//! депозита. У DEX — приход на свой кошелёк в квитанции, привязанный к одному выводу (deposit_log_claim): второй раз тот же
//! приход не засчитывается. Решение 624: в пакетной выплате приходов на кошелёк может быть несколько — берётся тот, чья сумма
//! равна сумме вывода с комиссией или без неё; такого нет — не доказано.
//! Кто вызывает: find.rs (seek). От чего зависит: clue.rs, шлюз. Настройки: нет.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{Transfer, TransferStatus};
use crate::gateway::contract::{DepositClaim, Venue};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::clue::Clue;
use super::find::Way;
use super::row::venue;

/// Зачисление по хешу. Ошибки: сбой запроса, записи нет, приход этого хеша не привязать к выводу.
pub(super) async fn deposit(to: &Arc<dyn Venue>, x: &Way<'_>, clue: &Clue, tx: &str) -> GatewayResult<Transfer> {
    let Some(coins) = &clue.coins else {
        return Err(GatewayError::new(ErrorCode::NotApplicable, Some(venue(x.to)), "монета перевода не записана"));
    };
    if !to.needs_deposit_claim(&coins.1) {
        return to.deposit_status(&coins.1, tx).await;
    }
    let mut claim = DepositClaim {
        sender: venue(x.from),
        withdrawal_id: clue.sent.as_ref().map_or_else(|| tx.to_string(), |t| t.venue_ref.clone()),
        deal: x.id.to_string(),
        expected: None,
    };
    // Приход один — его и засчитать; сумма больше выведенной — не этот вывод.
    let mut last = to.deposit_status_for(&coins.1, tx, &claim, None).await;
    for sum in sums(clue) {
        if !matches!(&last, Err(e) if e.code == ErrorCode::DepositNotCredited) {
            break;
        }
        claim.expected = Some(sum);
        last = to.deposit_status_for(&coins.1, tx, &claim, None).await;
    }
    let most = clue.sent.as_ref().map(|t| t.amount);
    match last {
        Ok(t) if t.status == TransferStatus::Credited && most.is_some_and(|m| t.amount > m) => Err(GatewayError::new(
            ErrorCode::DepositNotCredited,
            Some(venue(x.to)),
            format!("пришло {} — больше выведенного: это не тот вывод", t.amount),
        )),
        r => r,
    }
}

/// Суммы, которые могли прийти: вывод без комиссии и целиком. Комиссия неизвестна — сверять не с чем.
pub(crate) fn sums(clue: &Clue) -> Vec<Decimal> {
    let Some(t) = &clue.sent else { return vec![] };
    let Some(fee) = t.fee.as_ref().filter(|f| f.asset == t.asset.ticker) else {
        return vec![t.amount];
    };
    vec![t.amount - fee.amount, t.amount]
}
