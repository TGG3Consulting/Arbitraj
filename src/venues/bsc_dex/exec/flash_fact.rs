//! Файл: venues/bsc_dex/exec/flash_fact.rs
//! Что делает: решение 566 (проект 4.9 «Сделка», 5.1 S8a; К24) — факт цикла режима займа по квитанции: событие
//! CycleDone(lender, token, amount, fee, profit) НАШЕГО заёмщика (адрес лога = заёмщик, token = база) и перевод базы
//! кошельку не меньше profit (Transfer, EIP-20). Итог цикла по контракту ядра (core/cycle_fact_flash.rs): input — сумма
//! займа, output — выход цикла до возврата займа (= займ + комиссия + прибыль), loan_fee — комиссия кредитора, lender —
//! кредитор; газ и цепочка — из итога отправки (exec/result.rs). Нет события или перевод меньше — OutcomeUnknown с
//! фактом транзакции (человек; деньги займа в любом случае атомарны — И1).
//! Кто вызывает: exec/cycle_flash.rs (живой цикл, проба — done_of), resolve_cycle.rs (позднее выяснение).
//! От чего зависит: exec/flash/abi.rs (CycleDone), exec/{fill, cycle_ref}.rs, send/track.rs (Receipt), num.rs.
//! Настройки: нет.

use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, LogData, U256};

use crate::core::types::{CycleTradeResult, TradeResult, TradeStatus};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::super::quote::cycle_cost::Rates;
use super::super::send::track::Receipt;
use super::cycle_ref::FlashRef;
use super::flash::abi::FlashCycle::CycleDone;

/// Что делает: (сумма займа, комиссия, прибыль) из события CycleDone с токеном base. None — не это событие. Ошибок нет.
pub fn done_of(ld: &LogData, base: Address) -> Option<(U256, U256, U256)> {
    if ld.topics().first() != Some(&CycleDone::SIGNATURE_HASH) {
        return None;
    }
    let e = CycleDone::decode_log_data(ld).ok()?;
    (e.token == base).then_some((e.amount, e.fee, e.profit))
}

/// Что делает: итог цикла займа по квитанции (см. шапку). Принимает: окружение, итог отправки (газ, цепочка, запрос),
/// квитанцию, (кошелёк, база, decimals базы), заёмщика и кредитора, курсы сделки. Возвращает: CycleTradeResult.
/// Ошибки: OutcomeUnknown (события нет, перевод меньше прибыли, суммы не числа) — с фактом транзакции.
pub fn apply(
    ctx: &Ctx,
    mut t: TradeResult,
    rc: &Receipt,
    (wallet, base, dec): (Address, Address, u8),
    f: &FlashRef,
    r: &Rates,
) -> GatewayResult<CycleTradeResult> {
    let unknown = |why: String| {
        let e = ctx.err(ErrorCode::OutcomeUnknown, format!("цикл займа tx {}: {why} — исход проверяет человек", t.venue_ref));
        match t.chain.clone() {
            Some(c) => e.with_tx(c),
            None => e,
        }
    };
    let done = rc
        .logs
        .iter()
        .filter(|l| l.address() == f.borrower)
        .find_map(|l| done_of(&l.inner.data, base))
        .ok_or_else(|| unknown(format!("в блоке, но события CycleDone заёмщика {:#x} нет", f.borrower)))?;
    let (amount, fee, profit) = done;
    let got = super::fill::moved(rc, base, Some(f.borrower), Some(wallet));
    if got < profit {
        return Err(unknown(format!("кошельку переведено {got} базы < прибыли события {profit}")));
    }
    let d = |v: U256| num::to_decimal(v, dec);
    let (Some(amount), Some(fee), Some(profit)) = (d(amount), d(fee), d(profit)) else {
        return Err(unknown(format!("суммы события не числа: займ {amount}, комиссия {fee}, прибыль {profit}")));
    };
    let output = amount + fee + profit;
    t.status = TradeStatus::Filled;
    t.filled_qty = amount;
    t.avg_price = if amount.is_zero() { amount } else { output / amount };
    Ok(CycleTradeResult {
        input: amount,
        output,
        base_usdt: r.base_usdt,
        bnb_usdt: r.bnb_usdt,
        trade: t,
        loan_fee: fee,
        lender: Some(f.lender.clone()),
    })
}
