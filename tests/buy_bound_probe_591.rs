//! Файл: tests/buy_bound_probe_591.rs
//! Что делает: решение 591 (В10, В1) — откат покупки по минимуму выхода до отправки (проба, симуляция бандла, оценка газа):
//! с признаком — «цена ушла» (пересчёт 381), без признака, у продажи и при иной причине — как раньше. Ответы узла —
//! записанные откаты ПОКУПКИ tests/data/buy_bound_591/revert.json (роутер, исполнители v5 и v6, роутеры V2 и V3); тексты с
//! селектором и «minOut» — журнал бота: SMARS 10.11, PIG 09.11, BILL 14.12 (там — продажи).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec::{ur_short, executor::remeasure_bare}, tests/buy_bound_common. Моков нет.

mod buy_bound_common;

use serde_json::json;

use arb::core::types::{Side, TradeRequest, VenueId};
use arb::gateway::buy_bound::scope;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::errors::Op;
use arb::venues::bsc_dex::exec::executor::remeasure_bare::buy_short;
use arb::venues::bsc_dex::exec::ur_short;
use arb::venues::bsc_dex::node::jsonrpc::parse_text;

use buy_bound_common::{bounded, mark, read, req};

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
    let router = |r: &TradeRequest, res: &[CallResult]| {
        ur_short::judged(r, res, Err(err(smars)))
            .unwrap_err()
            .price_moved
    };
    let (buy, sell) = (req(Side::Buy, &m), req(Side::Sell, &m));
    let (short, other) = ([reply(smars)], [reply("execution reverted: STF")]);
    scope(mark(&m), async {
        assert!(executor(&buy, "execution reverted: minOut"));
        assert!(executor(&buy, "execution reverted: 0x"));
        assert!(!executor(&buy, "execution reverted: deadline"));
        assert!(!executor(&sell, "execution reverted: minOut"));
        assert!(router(&buy, &short) && !router(&buy, &other) && !router(&sell, &short));
        assert!(ur_short::unsent(&buy, err(smars)).price_moved);
        assert!(!ur_short::unsent(&buy, err("execution reverted: STF")).price_moved);
    })
    .await;
    assert!(!executor(&buy, "execution reverted: minOut") && !router(&buy, &short));
    assert_eq!(ur_short::unsent(&buy, err(smars)).code, ErrorCode::NoRoute);
}

/// Записанные откаты покупки: селектор — только в error.data, returnData пуст; у исполнителей нет и его.
#[tokio::test]
async fn every_recorded_buy_revert_is_a_moved_price_at_each_step_before_sending() {
    let m = bounded();
    let (buy, sell) = (req(Side::Buy, &m), req(Side::Sell, &m));
    let record = read("buy_bound_591/revert.json");
    let mut seen = 0;
    for row in record["cases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["rows"].as_array().unwrap())
    {
        let name = row["case"].as_str().unwrap();
        let sim: CallResult = serde_json::from_value(row["simulate"].clone()).unwrap();
        let probe = || GatewayError::new(ErrorCode::NoRoute, None, format!("проба: {}", sim.why()));
        // Оценка газа: ответ узла разбирает тот же код, что в боте.
        let gas = || parse_text(&row["estimate"].to_string(), "узел", Op::Read).unwrap_err();
        assert_eq!(gas().code, ErrorCode::SwapReverted, "{name}");
        let executor = name.starts_with("исполнитель");
        let step = |r: &TradeRequest| {
            let probed = match executor {
                true => buy_short(r, &sim, probe()),
                false => ur_short::judged(r, std::slice::from_ref(&sim), Err(probe())).unwrap_err(),
            };
            let bundle =
                ur_short::unsent(r, ur_short::with_data(std::slice::from_ref(&sim), probe()));
            (
                probed.price_moved,
                ur_short::unsent(r, gas()).price_moved,
                bundle.price_moved,
            )
        };
        let marked = scope(mark(&m), async { (step(&buy), step(&sell)) }).await;
        // Бандл — только роутеры: пустой откат исполнителя в нём не встречается.
        assert_eq!(marked.0, (true, true, !executor), "{name}");
        assert_eq!(marked.1, (false, false, false), "{name}: продажа");
        assert_eq!(step(&buy), (false, false, false), "{name}: без признака");
        let same = ur_short::unsent(&buy, gas());
        assert_eq!(
            (same.code, same.message),
            (gas().code, gas().message),
            "{name}"
        );
        seen += 1;
    }
    assert_eq!(seen, 6);
}

/// Отказ каналов и ошибка с «чем найти» — транзакция подписана и могла уйти: новой покупки нет.
#[tokio::test]
async fn a_submitted_purchase_is_never_replanned() {
    let m = bounded();
    let buy = req(Side::Buy, &m);
    let text = "код 3: execution reverted: 0x849eaf98";
    let e = |code| GatewayError::new(code, None, text);
    let mut waiting = e(ErrorCode::SwapReverted);
    waiting.pending = Some(Box::default());
    scope(mark(&m), async {
        assert!(ur_short::unsent(&buy, e(ErrorCode::SwapReverted)).price_moved);
        assert!(!ur_short::unsent(&buy, e(ErrorCode::ChannelRejected)).price_moved);
        assert!(!ur_short::unsent(&buy, waiting).price_moved);
    })
    .await;
}
