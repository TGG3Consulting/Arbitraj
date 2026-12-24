//! Файл: tests/withdraw_final_621.rs
//! Что проверяет: решение 621 — «вывод отклонён» (WithdrawRejected) адаптер отдаёт только при окончательном отказе или отмене:
//! по нему бот возвращает монеты в учёт на отправителе. Записанных отказов OKX и Kraken нет — слова статусов из официальной
//! документации (сверено 24.12.2026):
//! - OKX https://www.okx.com/docs-v5/en/, Get withdrawal history: «Final stage» — -2, -1, 2; -3 «Canceling» — ещё «in progress»;
//! - Poloniex https://api-docs.poloniex.com/spot/api/private/wallet: «COMPLETE ERROR» — без описания;
//! - Kraken https://docs.kraken.com/api-reference/funding-beta/list-funding-withdrawals: pending, success, failed.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::venues::{okx, kraken, kucoin, poloniex}.

use arb::core::types::TransferStatus as S;
use arb::gateway::errors::{ErrorCode as E, GatewayResult};
use arb::venues::{kraken, kucoin, okx, poloniex};
use serde_json::json;

fn code(r: GatewayResult<S>) -> Result<S, E> {
    r.map_err(|e| e.code)
}

#[test]
fn okx_refuses_only_at_the_final_stage() {
    let of = |state: &str| code(okx::transfers::status("w1", &json!({ "wdId": "w1", "state": state })));
    assert_eq!((of("-1"), of("-2")), (Err(E::WithdrawRejected), Err(E::WithdrawRejected)));
    assert_eq!(of("2"), Ok(S::Sent));
    for state in ["-3", "0", "1", "4", "5", "6", "7", "8", "9", "10", "12", "15", "16", "17", "19"] {
        assert_eq!(of(state), Ok(S::Pending), "{state}");
    }
    assert_eq!(code(okx::transfers::status("w1", &json!({ "wdId": "w1" }))), Err(E::BadResponse), "state нет");
}

#[test]
fn kraken_refuses_only_failed() {
    let of = |status: &str| code(kraken::transfers::status("w1", &json!({ "withdrawal_id": "w1", "status": status })));
    assert_eq!((of("failed"), of("success"), of("pending")), (Err(E::WithdrawRejected), Ok(S::Sent), Ok(S::Pending)));
    for word in ["canceling", "on_hold", "Failed", ""] {
        assert_eq!(of(word), Err(E::BadResponse), "{word}");
    }
    let seen = json!({ "status": "pending", "onchain_transaction": "0xab" });
    assert_eq!(code(kraken::transfers::status("w1", &seen)), Ok(S::Sent));
}

#[test]
fn poloniex_error_is_not_a_refusal_when_there_is_a_hash() {
    let of = |status: &str, txid: &str, sent: bool| code(poloniex::transfers::status("7", &json!({ "status": status, "txid": txid }), sent));
    assert_eq!(of("COMPLETE ERROR", "", false), Err(E::WithdrawRejected));
    assert_eq!((of("COMPLETE ERROR", "0xab", false), of("COMPLETE ERROR", "0xab", true)), (Ok(S::Sent), Ok(S::Sent)), "хеш в записи — ждём получателя");
    assert_eq!(of("COMPLETE ERROR", "", true), Err(E::BadResponse), "хеш знает только бот");
    assert_eq!((of("COMPLETED", "0xab", true), of("PROCESSING", "", false)), (Ok(S::Sent), Ok(S::Pending)));
    assert_eq!(of("CANCELLED", "", false), Err(E::BadResponse));
}

/// Код отказа заявки в ответе на другой вопрос (статус, справочник) об этом выводе не говорит.
#[test]
fn refusal_codes_belong_to_the_request_itself() {
    for c in ["58200", "58202", "58205", "58206", "58237"] {
        assert_eq!(okx::errors::from_code(c, "x", okx::errors::Op::Other, "{}").code, E::BadResponse, "{c}");
    }
    for c in ["260210", "110003"] {
        assert_eq!(kucoin::errors::from_code(c, "x", kucoin::errors::Op::Other, "{}").code, E::BadResponse, "{c}");
    }
    assert_eq!(okx::errors::from_code("58200", "x", okx::errors::Op::Withdraw, "{}").code, E::WithdrawRejected);
    assert_eq!(kucoin::errors::from_code("260210", "x", kucoin::errors::Op::Withdraw, "{}").code, E::WithdrawRejected);
}
