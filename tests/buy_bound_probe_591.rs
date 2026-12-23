//! Файл: tests/buy_bound_probe_591.rs
//! Что делает: решение 591 (В10) — откат пробы покупки по минимуму выхода до отправки: с признаком — «цена ушла» (пересчёт
//! 381), без признака, у продажи и при иной причине — как раньше. Тексты отката — журнал бота: PIG 09.11, BILL 14.12,
//! SMARS 10.11 (там — продажи; здесь те же ответы узла у покупки).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec::{ur_short, executor::remeasure_bare}, tests/buy_bound_common. Моков нет.

mod buy_bound_common;

use serde_json::json;

use arb::core::types::{Side, TradeRequest, VenueId};
use arb::gateway::buy_bound::scope;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::executor::remeasure_bare::buy_short;
use arb::venues::bsc_dex::exec::ur_short;

use buy_bound_common::{bounded, mark, req};

/// В10: ответы узла PIG (minOut), BILL (пустой откат v5) и SMARS (V2TooLittleReceived).
#[tokio::test]
async fn a_probe_reverted_by_the_minimum_is_a_moved_price_only_for_the_marked_buy() {
    let m = bounded();
    let reply = |text: &str| -> CallResult {
        let error = json!({"code": 3, "message": text});
        let v = json!({"status": "0x0", "returnData": "0x", "gasUsed": "0x1", "error": error});
        serde_json::from_value(v).unwrap()
    };
    let err = |text: &str| {
        let text = format!("симуляция: код 3: {text}");
        GatewayError::new(ErrorCode::NoRoute, Some(VenueId("bsc_dex".into())), text)
    };
    let executor = |r: &TradeRequest, t: &str| buy_short(r, &reply(t), err(t)).price_moved;
    let smars = "execution reverted: 0x849eaf98";
    let router = |r: &TradeRequest, short: Option<&str>| {
        ur_short::judged(r, short, Err(err(smars)))
            .unwrap_err()
            .price_moved
    };
    let (buy, sell) = (req(Side::Buy, &m), req(Side::Sell, &m));
    let short = ur_short::too_little(&[], smars);
    assert_eq!(short, Some("V2TooLittleReceived"));
    scope(mark(&m), async {
        assert!(executor(&buy, "execution reverted: minOut"));
        assert!(executor(&buy, "execution reverted: 0x"));
        assert!(!executor(&buy, "execution reverted: deadline"));
        assert!(!executor(&sell, "execution reverted: minOut"));
        assert!(router(&buy, short) && !router(&buy, None) && !router(&sell, short));
        assert!(ur_short::bundle(&buy, err(smars)).price_moved);
        assert!(!ur_short::bundle(&buy, err("execution reverted: STF")).price_moved);
    })
    .await;
    assert!(!executor(&buy, "execution reverted: minOut") && !router(&buy, short));
    assert_eq!(ur_short::bundle(&buy, err(smars)).code, ErrorCode::NoRoute);
}
