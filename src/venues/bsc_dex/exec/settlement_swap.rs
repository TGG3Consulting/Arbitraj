//! Файл: venues/bsc_dex/exec/settlement_swap.rs.
//! Что делает: резерв очереди кошелька до первой сетевой отправки поручения с журналом шага (reserve:
//! exec/txs.rs при settlement_intent::active — RFQ hashflow / hanji; fermi/execute_submit.rs) и дебет/кредит токена
//! кошелька по событиям квитанции (amount: exec/result.rs).
//! Решение 539 (шаг 4, часть 3 удаления денежного круга): исполнение денежного свопа круга (trade — вход
//! Venue::trade_settlement_swap, отметка транзакции marker, контекст with_parse) удалено — его никто не вызывал после
//! части 2 (решение 529). Имя файла оставлено: reserve и amount живые.
//! Кто вызывает: exec/txs.rs, fermi/execute_submit.rs, exec/result.rs.
//! От чего зависит: очередь nonce кошелька (wallet/nonce.rs, wallet/persist.rs, storage/wallet_queue.rs),
//! exec/fill.rs, send/receipt.rs.
//! Настройки: нет своих.
use super::super::{ctx::Ctx, send, wallet};
use super::fill;
use crate::core::types::Side;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;

/// Резерв сохраняется до первого сетевого запроса даже при отмене future в send::dispatch.
pub(in crate::venues::bsc_dex) async fn reserve(
    ctx: &Ctx,
    slot: &wallet::nonce::Slot,
    hash: B256,
    nonce: u64,
) -> GatewayResult<()> {
    let w = ctx.wallet()?;
    let state = slot.hold().halt(
        "Ожидается подтверждение денежной операции".into(),
        nonce,
        hash,
    );
    let body =
        serde_json::to_string(&state).map_err(|e| ctx.err(ErrorCode::Internal, e.to_string()))?;
    // Решение 497 (W1, место №5): остановка уже в памяти Nonces, запись — без ожидания коммита.
    let done = wallet::persist::done(ctx, &w.queue_key);
    crate::storage::wallet_queue::save(ctx.journal.db(), &w.queue_key, body, done);
    Ok(())
}

/// Дебет или кредит токена кошелька из событий прямо этой транзакции, с возвратом излишка и без округления средней цены.
pub fn amount(
    receipt: &send::receipt::Receipt,
    wallet: Address,
    token: Address,
    side: Side,
    decimals: u8,
) -> Option<Decimal> {
    let debit = fill::moved(receipt, token, Some(wallet), None);
    let credit = fill::moved(receipt, token, None, Some(wallet));
    let units = match side {
        Side::Buy => debit.checked_sub(credit)?,
        Side::Sell => credit.checked_sub(debit)?,
    };
    super::super::num::to_decimal(units, decimals)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base_receipt_values_the_wallet_in_its_actual_cash_token() {
        let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../../tests/data/hashflow_direct_2026-11-26/swaps.json"
        ))
        .unwrap();
        let row = rows
            .iter()
            .find(|r| {
                r["transaction_hash"]
                    == "0xc285ebd7544a1f98920fd63edaf02f7d27c0a2a0d6943fcb3571a4aea687d72c"
            })
            .unwrap();
        let receipt: send::receipt::Receipt =
            serde_json::from_value(row["receipt"].clone()).unwrap();
        let wallet = row["from"].as_str().unwrap().parse().unwrap();
        let quote = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
            .parse()
            .unwrap();
        assert_eq!(
            amount(&receipt, wallet, quote, Side::Sell, 6),
            Some(Decimal::new(26602020, 6))
        );
        assert_eq!(amount(&receipt, wallet, quote, Side::Buy, 6), None);
        assert_eq!(
            amount(&receipt, Address::ZERO, quote, Side::Sell, 6),
            Some(Decimal::ZERO)
        );
    }
}
