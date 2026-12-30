//! Файл: core/cycle_fact_flash.rs
//! Что делает: решение 567 (К24, Т2) — учёт исполненного цикла РЕЖИМА ЗАЙМА (ветка cycle_fact::filled): вложено = 0
//! (деньги цикла — займ, не кошелька), выручка = прибыль × курс базы в USD-монете сети, комиссия займа — затрата
//! CostKind::ProtocolFee («комиссия займа у {кредитор}» в хронологии; CostKind не расширяется). Газ, approve и чаевые —
//! общей частью cycle_fact::filled. Контракт итога адаптера (этап 6, exec/flash_fact.rs): input — сумма займа, output —
//! выход цикла до возврата займа, loan_fee — комиссия кредитора (база), lender — кредитор; прибыль кошелька (то, что
//! заёмщик перевёл кошельку, CycleDone) = output − input − loan_fee.
//! Кто вызывает: core/cycle_fact.rs (filled), core/proceeds_pot.rs (gain — приход в копилку выручки).
//! От чего зависит: deal.rs, deal_book.rs, core/types (CycleTradeResult, CostKind).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{CostKind, CycleTradeResult};

use super::deal::Deal;

/// Что делает: прибыль цикла в базе на кошельке: режим займа — output − input − loan_fee; режим кошелька — output −
/// input (решение 571: в копилку выручки — только прибыль, рабочие деньги базы не трогаются). Принимает: итог. Ошибок нет.
pub fn gain(r: &CycleTradeResult) -> Decimal {
    if r.lender.is_some() {
        r.output - r.input - r.loan_fee
    } else {
        r.output - r.input
    }
}

/// Что делает: вложено/выручка/комиссия займа и строка хронологии режима займа. Принимает: сделку, итог, курс базы в
/// USD-монете сети (уже с курсом плана), подпись валюты сети. Ошибок нет.
pub fn book(deal: &mut Deal, r: &CycleTradeResult, base_usdt: Decimal, cash: &str) {
    let lender = r.lender.clone().unwrap_or_default();
    let profit = gain(r);
    enter(deal, (profit, r.loan_fee), base_usdt);
    let t = &deal.direction.asset.ticker;
    deal.note(format!(
        "Заём {} {t} у {lender}, комиссия займа у {lender} {} {t}, прибыль {} {t} (≈ {} {cash})",
        r.input,
        r.loan_fee,
        profit,
        (profit * base_usdt).round_dp(4)
    ));
}

/// Деньги займа в сделке: вложено 0, выручка — прибыль ДО комиссии займа, комиссия — затратой. Решение 720: прежде выручка была уже без
/// комиссии, и она вычиталась из итога дважды. Принимает: сделку, (прибыль на кошельке, комиссия) в базе, курс базы. Ошибок нет.
fn enter(deal: &mut Deal, (profit, fee): (Decimal, Decimal), base_usdt: Decimal) {
    deal.invested = Decimal::ZERO;
    deal.proceeds = (profit + fee) * base_usdt;
    super::deal_book::spend(deal, CostKind::ProtocolFee, fee * base_usdt);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{Asset, Direction, VenueId};
    use serde_json::Value;

    /// Прибыль на кошельке 1, комиссия займа 0,5: итог сделки до газа — 1, а не 0,5.
    #[test]
    fn the_loan_fee_is_taken_once() {
        let asset = Asset { chain: None, ticker: "WETH".into(), contract: None };
        let at = VenueId("eth_dex".into());
        let d = Direction { asset, buy_on: at.clone(), sell_on: at, buy_cash: crate::core::types::Cash::Base, sell_cash: crate::core::types::Cash::Base };
        let mut deal = Deal::new("займ".into(), d, Value::Null, Decimal::ZERO);
        enter(&mut deal, (Decimal::ONE, Decimal::new(5, 1)), Decimal::from(2));
        assert_eq!(deal.proceeds - deal.invested - deal.spent, Decimal::from(2));
    }
}
