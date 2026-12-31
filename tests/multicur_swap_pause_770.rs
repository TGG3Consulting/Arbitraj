//! Файл: tests/multicur_swap_pause_770.rs
//! Что проверяет: решение 770, П6.2 — пауза покупки «ждёт пополнения» и обмен валют: ордер обмена держит ожидаемую валюту в резерве покупок; биржа ордер отклонила —
//! ожидаемого не будет, резерв меньше, и пауза направления снята.
//! Проверка механизма, не запись: биржа и числа составлены. Паузы одни на процесс, поэтому тест в файле один.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod t533_common;

use arb::core::cash_return_state::Swap;
use arb::core::{cash_swap, route_funds as rf};
use arb::gateway::errors::ErrorCode;
use multicur_money_common::{keep, way};
use multicur_net_common::{ETHEREUM, big};
use multicur_swap_common::*;

#[test]
fn refused_swap_releases_the_paused_buy() {
    big(async {
        let (core, bank) = stand("770-pause").await;
        bank.put("USDC", "100");
        bank.act(&[Act::HangNo(ErrorCode::OrderRejected)]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("ордер", &core, || bank.sent().len() == 1).await;
        let d = way(Some(ETHEREUM.chain()), "mexc", "bingx");
        assert!(rf::hold(&d, rf::epoch(&d.buy_on, &d.buy_cash), chrono::Utc::now()));
        a_while().await;
        assert!(rf::waiting(&d).is_some(), "ордер ещё идёт");
        bank.open();
        until("пауза снята", &core, || rf::waiting(&d).is_none()).await;
        assert!(matches!(step(&core, "a1"), Swap::Refused { .. }));
    });
}
