//! Тесты fills.rs: комиссия вывода при тикере биржи, отличном от показного, — на живой записи вывода BNB с Poloniex
//! (tests/data/poloniex_withdraw_alias_2026-11-23/ledger.json: у биржи монета «BSC», контракта в статусе нет — так же
//! отдают статус вывода gate, bitget, kucoin, xt, phemex, bybit, okx, kraken, coinex). Отправлено 0,71650811,
//! дошло 0,71572752, комиссия 0,00078059 — ровно разница: второй раз в затраты её вносить нельзя (решение 618).

use super::{transfer, withdrawal_in_received};
use crate::core::deal::Deal;
use crate::core::types::{Asset, ChainId, CostKind, Direction, Transfer};
use rust_decimal::Decimal;
use serde_json::Value;

#[test]
fn confirmed_contract_and_network_allow_the_exchange_ticker_only_for_withdrawal_fees() {
    let record: Value = serde_json::from_str(include_str!(
        "../../tests/data/poloniex_withdraw_alias_2026-11-23/ledger.json"
    ))
    .unwrap();
    let sent: Transfer = serde_json::from_value(record["sent"].clone()).unwrap();
    let credited: Transfer = serde_json::from_value(record["credited"].clone()).unwrap();
    let mut fee = sent.fee.unwrap();
    let underlying = &credited.asset;
    let same = Asset {
        ticker: fee.asset.clone(),
        ..underlying.clone()
    };
    // От получателя уже получено ровно sent.amount - fee.amount. По подтверждённой монете
    // расход снова добавлять нельзя, хотя у отправителя она записана под другим тикером.
    assert_eq!(sent.amount - fee.amount, credited.amount);
    assert!(withdrawal_in_received(
        &fee,
        &same,
        underlying,
        underlying.ticker.as_str()
    ));
    assert!(!withdrawal_in_received(
        &fee,
        &sent.asset,
        underlying,
        underlying.ticker.as_str()
    ));
    let mut other = same.clone();
    other.chain = Some(ChainId("arbitrum".into()));
    assert!(!withdrawal_in_received(
        &fee,
        &other,
        underlying,
        underlying.ticker.as_str()
    ));
    fee.kind = CostKind::TransferGas;
    assert!(!withdrawal_in_received(
        &fee,
        &same,
        underlying,
        underlying.ticker.as_str()
    ));
    fee.kind = CostKind::WithdrawFee;
    fee.asset = "USDT".into();
    assert!(!withdrawal_in_received(
        &fee,
        &same,
        underlying,
        underlying.ticker.as_str()
    ));
}

/// Живая запись через учёт сделки: справочник знает имя монеты у отправителя — комиссия не идёт в затраты; не знает —
/// чужое имя, пробует перевести в валюту учёта (курса в тесте нет — строка хронологии), как раньше.
#[tokio::test]
async fn recorded_alias_fee_is_counted_once() {
    let record: Value = serde_json::from_str(include_str!(
        "../../tests/data/poloniex_withdraw_alias_2026-11-23/ledger.json"
    ))
    .unwrap();
    let sent: Transfer = serde_json::from_value(record["sent"].clone()).unwrap();
    let credited: Transfer = serde_json::from_value(record["credited"].clone()).unwrap();
    assert!(sent.asset.contract.is_none() && sent.asset.ticker != credited.asset.ticker);
    let path = std::env::temp_dir().join(format!("arb-fee-618-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    for known in [false, true] {
        if known {
            let key = (sent.venue.clone(), credited.asset.clone());
            let name = (sent.asset.ticker.clone(), None);
            let mut m = crate::core::engine::wr(&core.inner.tickers);
            m.venue_ticker.insert(key, name);
        }
        let d = Direction {
            asset: credited.asset.clone(),
            buy_on: sent.venue.clone(),
            sell_on: credited.venue.clone(),
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        };
        let mut deal = Deal::new(format!("fee-{known}"), d, Value::Null, Decimal::ZERO);
        deal.qty = sent.amount;
        transfer(
            &core,
            &mut deal,
            &sent,
            &credited,
            &credited.venue,
            Decimal::ONE,
        )
        .await;
        assert_eq!((deal.qty, deal.spent), (credited.amount, Decimal::ZERO));
        let tried = deal
            .timeline
            .iter()
            .any(|(_, t)| t.contains("не пересчитана в USDT"));
        assert_eq!(tried, !known, "{:?}", deal.timeline);
    }
}
