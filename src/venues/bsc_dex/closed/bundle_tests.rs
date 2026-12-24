//! Файл: venues/bsc_dex/closed/bundle_tests.rs
//! Что делает: тесты тела бандла и разбора ответов строителей. Ответы — примеры из документации строителей (открыта
//! 24.12.2026): живых записей нет, строителям ничего не отправлялось. От чего зависит: bundle.rs.

use super::*;

#[test]
fn one_transaction_for_the_exact_block_and_no_allowed_reverts() {
    let b = body(&[Bytes::from(vec![2, 1])], 24_000_001);
    assert_eq!(b["method"], "eth_sendBundle");
    assert_eq!(b["params"], json!([{"txs": ["0x0201"], "blockNumber": "0x16e3601"}]));
}

#[test]
fn replies_from_the_documentation() {
    // Titan.
    let titan = r#"{"result":{"bundleHash":"0x164d7d41f24b7f333af3b4a70b690cf93f636227165ea2b699fbb7eed09c46c7"},"error":null,"id":1}"#;
    assert_eq!(reply(200, titan), Reply::Accepted);
    // BuilderNet.
    let net = r#"{"id":1,"jsonrpc":"2.0","result":{"bundleHash":"0x01","receivedTimestampMs":1718030000123.456}}"#;
    assert_eq!(reply(200, net), Reply::Accepted);
    // Eureka: предел запросов и ошибка параметров.
    assert!(matches!(reply(200, r#"{"jsonrpc":"2.0","result":null,"id":1}"#), Reply::Rejected(_)));
    let bad = r#"{"jsonrpc":"2.0","error":{"code":-32602,"message":"failed to parse bundle"},"id":1}"#;
    assert_eq!(reply(200, bad), Reply::Rejected("failed to parse bundle (HTTP 200)".into()));
    // Не JSON-RPC или сбой сервера с любым телом — бандл мог дойти.
    for (status, text) in [(502, "<html>"), (200, "ok"), (401, ""), (408, bad), (500, bad), (503, titan)] {
        assert!(matches!(reply(status, text), Reply::Unclear(_)), "{status} {text}");
    }
}
