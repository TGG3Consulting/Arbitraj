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
    deal.invested = Decimal::ZERO;
    deal.proceeds = profit * base_usdt;
    super::deal_book::spend(deal, CostKind::ProtocolFee, r.loan_fee * base_usdt);
    let t = &deal.direction.asset.ticker;
    deal.note(format!(
        "Заём {} {t} у {lender}, комиссия займа у {lender} {} {t}, прибыль {} {t} (≈ {} {cash})",
        r.input,
        r.loan_fee,
        profit,
        (profit * base_usdt).round_dp(4)
    ));
}
