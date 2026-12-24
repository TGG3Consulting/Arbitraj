//! Файл: tests/kyber_transfer_unknown_611.rs
//! Что проверяет: решение 611 — перевод монеты из кошелька через KyberSwap (venues/kyberswap/transfer.rs withdraw), который
//! узел мог принять, — «исход неизвестен», а не код, по которому правило шлюза может повторить вывод. Настоящий транспорт
//! адаптера и локальный узел JSON-RPC; ответы — по протоколу, числа и ключ — параметр теста (записи узла нет):
//! - узел принял транзакцию, квитанции к сроку нет — OutcomeUnknown с фактом транзакции (отмен у KyberSwap нет);
//! - на eth_sendRawTransaction ответ оборван, HTTP 502, «already known» или «nonce too low» — то же;
//! - узел явно отказал («insufficient funds») — прежний код: перевод не ушёл.
//!
//! Решение 613: «nonce too low» при занятом номере — квитанция по хешу есть: перевод состоялся; нет — отказ NonceConflict, не
//! ушёл; лимит узла внутри JSON — RateLimited.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::kyberswap (transfer), arb::core::op_error, tests/kyber_611_common.

mod kyber_611_common;

use arb::core::op_error::OpError;
use arb::core::types::{Asset, Transfer, TransferStatus, VenueId, WithdrawRequest};
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::venues::kyberswap::transfer;
use kyber_611_common::{Node, USDT, parts};
use rust_decimal::Decimal;

async fn withdraw(mode: Node) -> GatewayError {
    match attempt(mode).await {
        Ok(t) => panic!("{mode:?}: ждали ошибку, а {t:?}"),
        Err(e) => e,
    }
}

async fn attempt(mode: Node) -> GatewayResult<Transfer> {
    let req = WithdrawRequest {
        venue: VenueId("kyberswap".into()),
        asset: Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) },
        network: "BSC".into(),
        address: "0x7f179f0808d7c43f750d154e026c07c069ae97ba".into(),
        amount: Decimal::new(5884, 2),
        deal_id: "k1".into(),
    };
    transfer::withdraw(&parts(mode).await.0, req).await
}

#[tokio::test]
async fn transfer_that_may_have_left_is_never_repeated() {
    let (known, low) = (Node::Refuses("already known"), Node::Refuses("nonce too low"));
    for mode in [Node::Accepts, Node::Drops, Node::Http502, known, low] {
        let e = withdraw(mode).await;
        assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{mode:?}: {}", e.message);
        assert!(e.tx.is_some(), "{mode:?}: факт транзакции в ошибке");
        assert!(!arb::gateway::rules::retry_allowed(e.code) && !OpError::from(&e).withdraw_unsent(), "{mode:?}");
    }
    let e = withdraw(Node::Refuses("insufficient funds for gas * price + value")).await;
    assert_eq!(e.code, ErrorCode::InsufficientBalance, "{}", e.message);
    assert!(OpError::from(&e).withdraw_unsent());
}

#[tokio::test]
async fn taken_nonce_is_settled_by_hash() {
    let t = attempt(Node::Taken { mined: true }).await.unwrap();
    assert_eq!(t.status, TransferStatus::Sent, "квитанция по хешу есть — перевод состоялся");
    for (mode, code) in [
        (Node::Taken { mined: false }, ErrorCode::NonceConflict),
        (Node::Limited, ErrorCode::RateLimited),
    ] {
        let e = withdraw(mode).await;
        assert_eq!((e.code, e.tx.is_none()), (code, true), "{mode:?}: {}", e.message);
        assert!(OpError::from(&e).withdraw_unsent(), "{mode:?}: перевод не ушёл");
    }
}
