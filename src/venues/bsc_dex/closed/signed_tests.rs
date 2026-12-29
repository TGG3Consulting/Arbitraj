//! Файл: venues/bsc_dex/closed/signed_tests.rs
//! Что проверяет: решение 671 — продажа по подписанной котировке, чей nonce заняла другая транзакция кошелька, а монету просит человек:
//! запись шага (settlement_intent) ещё открыта, но с фактом попытки ошибка проходит hashflow/dispatch.rs submit как есть, и просьба
//! доходит до ядра. Без факта submit отвечает «исход неизвестен» — вторая строка.
//! Кто вызывает: cargo test. От чего зависит: hashflow/{dispatch, recovery_tests}.rs, closed/sale.rs. Данные составлены, не запись.

use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;

use super::super::sale;
use crate::core::op_error::OpError;
use crate::core::risk_count;
use crate::core::types::{Asset, ChainId, DexRoute, RouteMode, SendMethod, Side, TradeRequest, TxOutcome};
use crate::gateway::closed_sale::{self, Why};
use crate::gateway::errors::ErrorCode;
use crate::gateway::pending::PendingRef;
use crate::gateway::settlement_intent as intent;
use crate::venues::bsc_dex::exec::{chain_tx, swap_ctx::SwapCtx};
use crate::venues::bsc_dex::hashflow::{
    native_send,
    recovery_tests::{directory, parts},
};
use crate::venues::bsc_dex::send::track_util::Tracked;

#[tokio::test]
async fn a_request_survives_the_open_step_of_a_signed_quote() {
    let p = parts(&directory("taken671", 1), 1, Address::repeat_byte(0x67)).await;
    let (hash, other, parse) = (B256::repeat_byte(1), B256::repeat_byte(2), SwapCtx::default());
    let marker = PendingRef {
        nonce: Some(3),
        venue_ref: Some(hash.to_string()),
        parse: serde_json::to_value(&parse).ok(),
        ..PendingRef::default()
    };
    for (fact, code) in [(true, ErrorCode::QueueHalted), (false, ErrorCode::OutcomeUnknown)] {
        let req = TradeRequest {
            venue: p.ctx.venue(),
            asset: Asset { chain: Some(ChainId("ethereum".into())), ticker: "COIN".into(), contract: Some(Address::repeat_byte(0x70)) },
            side: Side::Sell,
            qty: Decimal::ONE,
            worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
            deal_id: format!("д671-подпись-{fact}"),
            route: Some(DexRoute {
                mode: RouteMode::Rfq(B256::repeat_byte(3)),
                legs: vec![],
                block: 1,
                gas_units: 1,
                executable: true,
                exec_note: None,
            }),
            exit_position: true,
            remeasure: None,
            cash: crate::core::types::Cash::Base,
            client_id: None,
        };
        let send = async {
            intent::before_send(&marker).await?;
            if !fact {
                return Err(sale::back(&p.ctx, &req, "её забирает человек"));
            }
            let t = Tracked::bare(TxOutcome::NotIncluded, None);
            let mut chain = chain_tx::chain_tx(hash, 3, Vec::new(), SendMethod::Bundle, &t, None);
            chain.cancel_hash = Some(other);
            let e = p.ctx.err(ErrorCode::TxNotIncluded, "Nonce заняла другая транзакция кошелька").with_tx(chain);
            Err(sale::given(&p.ctx, &req, e))
        };
        let Err(e) = native_send(&p, &req, u64::MAX, 0, &parse, send).await else {
            panic!("продажа не вошла");
        };
        assert_eq!(e.code, code, "{}", e.message);
        if fact {
            assert_eq!(e.tx.as_ref().and_then(|t| t.cancel_hash), Some(other));
            assert!(!OpError::from(&e).sent, "в полёте ничего нет — ядро отдаёт монету человеку");
            assert!(!risk_count::counts(&e), "невход — не ошибка площадки");
            assert_eq!(closed_sale::take(&req.deal_id), Some(Why::Missed));
        }
    }
}
