//! Файл: tests/exec_range_mark.rs
//! Что делает: решение 683 — пометка «снято диапазоном исполнения» от адаптера до ошибки ядра. Ответы Binance — проверка
//! механизма, составлено по документации (enums.md «Expiry Reasons», rest-api.md, filters.md): живых записей нет.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::binance, arb::gateway::errors, arb::core::op_error,
//! tests/limits_662_common, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod limits_662_common;

use arb::core::op_error::OpError;
use arb::core::types::{Side, TradeResult, TradeStatus};
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::venues::binance::{ctx::Ctx, order_rules::Prepared, trade};
use limits_662_common::*;
use serde_json::{Value, json};

const RANGE: &str = "EXECUTION_RULE_PRICE_RANGE_EXCEEDED";
const PLACE: &str = "POST /api/v3/order?";
const KEYS: [(&str, &str); 2] = [("binance.api_key", "k"), ("binance.api_secret", "s")];

/// Ордер на 100 FAR с ответом `reply` — настоящей постановкой адаптера.
async fn place(e: &lost::Env, side: Side, kind: &str, reply: (u16, Value)) -> GatewayResult<TradeResult> {
    e.srv.on(PLACE, Some(reply));
    let p = Prepared {
        symbol: FAR.into(),
        qty: d("100"),
        price: d("0.5"),
        client_id: "s1".into(),
        params: vec![("symbol", FAR.into()), ("type", kind.into())],
    };
    let ctx: Ctx = crate::ctx_619!(binance, e, taps);
    trade::trade(&ctx, &Default::default(), req("binance", "FAR", side, "100", "0.5"), Some(p)).await
}

/// Помечена только продажа, снятая диапазоном с нулём, — лимитная и рыночная; код прежний, пометка доходит до ошибки ядра.
#[tokio::test]
async fn binance_marks_only_a_sale_cut_by_the_range() {
    let e = lost::env("mark683", "binance", &KEYS, &binance_settings()).await;
    for kind in ["LIMIT", "MARKET"] {
        let r = place(&e, Side::Sell, kind, (200, far_order(kind, "100", "0", RANGE))).await.unwrap_err();
        assert!(r.out_of_range && r.code == ErrorCode::OrderNotFilled, "{r:?}");
        let o = OpError::from(&r);
        assert!(o.out_of_range && o.code == Some(ErrorCode::OrderNotFilled) && !o.sent, "{o:?}");
    }
    let refuse = json!({"code": -1013, "msg": "Filter failure: PERCENT_PRICE_BY_SIDE"});
    let r = place(&e, Side::Sell, "LIMIT", (400, refuse)).await.unwrap_err();
    assert!(!r.out_of_range && r.code == ErrorCode::PriceOutOfRange, "{r:?}");
    // Часть исполнена, другая причина, покупка — итог, а не ошибка: помечать нечего.
    let other = far_order("LIMIT", "100", "0", "UNFILLED_IOC_QUANTITY_EXPIRED");
    for (side, reply, status) in [
        (Side::Sell, far_order("LIMIT", "100", "40", RANGE), TradeStatus::PartiallyFilled),
        (Side::Sell, other, TradeStatus::NotFilled),
        (Side::Buy, far_order("LIMIT", "100", "0", RANGE), TradeStatus::NotFilled),
    ] {
        assert_eq!(place(&e, side, "LIMIT", (200, reply)).await.unwrap().status, status);
    }
}

/// Пометка ничего, кроме себя, не меняет; без неё запись прежняя, старая запись без поля читается.
#[test]
fn the_mark_changes_nothing_else() {
    let plain = GatewayError::new(ErrorCode::OrderNotFilled, None, "ноль");
    let marked = plain.clone().out_of_range();
    let old = serde_json::to_value(&plain).unwrap();
    let mut new = serde_json::to_value(&marked).unwrap();
    assert!(old.get("out_of_range").is_none(), "{old}");
    assert_eq!(new.as_object_mut().unwrap().remove("out_of_range"), Some(json!(true)));
    assert_eq!(old, new);
    assert!(!serde_json::from_value::<GatewayError>(old).unwrap().out_of_range);

    let (a, b) = (OpError::from(&plain), OpError::from(&marked));
    assert_eq!((a.code, &a.message, a.sent, a.cancelled, a.price_moved), (b.code, &b.message, b.sent, b.cancelled, b.price_moved));
    assert!(!a.out_of_range && b.out_of_range);
    let answers = |e: &OpError| [e.retry_safe(), e.rejected_unsent(), e.outcome_unknown(), e.withdraw_unsent(), e.order_unsent()];
    assert_eq!(answers(&a), answers(&b));
    assert!(!OpError::from("ноль".to_string()).out_of_range, "у ошибки ядра пометки нет");
}
