//! Файл: core/settlement_convert_tests.rs
//! Что делает: проверки разбора итога пути возврата денежного круга (settlement_convert_miss.rs returned): IOC без
//! исполнения и частичный IOC — отметка «конверсия не прошла» с остатком; остаток округления до шага — пыль; цена хуже
//! лимита до ордера — отметка; прочий отказ пути — как раньше. Это исполнение круга (шаг 4, часть 2 — удаляется позже).
//! Запись остановленной сделки после удаления «Ручного управления» конверсии — settlement_convert_halted_tests.rs.
//! Итог IOC — как разбор ответа ордера адаптером (venues/mexc/order_state.rs: executedQty 0 → NotFilled).
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (ядро на временной базе, поручение круга, открытие сделки),
//! settlement_convert_miss.rs, settlement_cash.rs.

use super::engine::wr;
use super::settlement_cash::{PRICE_MISS, cash, price_miss};
use super::settlement_close_tests::{core, dec, mandate};
use super::settlement_convert_miss::returned;
use super::settlement_market::Market;
use super::settlement_state::{Leg, Path};
use super::settlement_transfer::Movement;
use super::types::{Side, TradeRequest, TradeResult, TradeStatus, Transfer, TransferStatus};
use crate::gateway::settlement_intent::SpotFill;
use rust_decimal::Decimal;

/// Правила пары расчётного актива (тикер «X» поручения mandate): шаг 1, без минимумов.
fn pair(core: &super::Core) {
    let p: crate::gateway::events::SpotPairState = serde_json::from_value(serde_json::json!({
        "ticker": "X", "status": 1, "online": true, "api_buy": true, "api_sell": true,
        "step_size": "1", "min_notional": null, "max_notional": null, "min_qty": null, "max_qty": null
    }))
    .unwrap();
    wr(&core.inner.market)
        .pairs
        .entry(super::types::VenueId("bingx".into()))
        .or_default()
        .insert("X".into(), p);
}

/// Итог IOC продажи расчётного актива так, как его отдаёт адаптер: исполнено filled за gross (без комиссий).
fn ioc(m: &Market, qty: &str, filled: &str, gross: &str) -> SpotFill {
    let filled = dec(filled);
    SpotFill {
        trade: TradeResult {
            request: TradeRequest {
                venue: m.cex.clone(),
                asset: m.asset.clone(),
                side: Side::Sell,
                qty: dec(qty),
                worst_price: dec("0.99"),
                deal_id: "t".into(),
                route: None,
                exit_position: true,
                remeasure: None,
            },
            status: if filled.is_zero() {
                TradeStatus::NotFilled
            } else {
                TradeStatus::PartiallyFilled
            },
            filled_qty: filled,
            avg_price: if filled.is_zero() {
                Decimal::ZERO
            } else {
                dec(gross) / filled
            },
            fees: vec![],
            venue_ref: "C02__ioc".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
        },
        gross_quote: dec(gross),
    }
}

/// Зачисление расчётного актива на биржу круга (перевод пути возврата). Ошибок нет.
fn moved(m: &Market, amount: &str) -> Movement {
    let t = |venue: &super::types::VenueId| Transfer {
        venue: venue.clone(),
        asset: m.asset.clone(),
        network: "BASE".into(),
        amount: dec(amount),
        status: TransferStatus::Credited,
        venue_ref: "r".into(),
        tx_hash: Some("0x01".into()),
        fee: None,
        updated_at: chrono::Utc::now(),
    };
    Movement {
        debited: None,
        sent: t(&m.dex),
        credit: t(&m.cex),
    }
}

fn path(m: &Market, id: &str, credited: &str, fill: Option<SpotFill>) -> Path {
    let p = mandate();
    Path {
        accounts: None,
        market: Some(m.clone()),
        plan: p.plan(
            id,
            Leg::Return {
                available_amount: dec(credited),
                minimum_price: dec("0.99"),
            },
        ),
        conversion: fill.map(|f| cash(m, &f, dec(credited)).unwrap()),
        movement: Some(moved(m, credited)),
        to_trading: None,
    }
}

#[tokio::test]
async fn zero_fill_ioc_goes_to_manual_with_all_usdc() {
    let core = core().await;
    pair(&core);
    let m = mandate().market;
    let p = path(&m, "t1", "21", Some(ioc(&m, "21", "0", "0")));
    let plan = p.plan.clone();
    let b = returned(&core, &m, &plan, Ok(p), dec("0.99"), false)
        .await
        .unwrap();
    assert_eq!((b.credited, b.held), (Decimal::ZERO, dec("21")));
    let miss = b
        .miss
        .expect("IOC без исполнения — запись «конверсия не прошла»");
    assert_eq!(miss.usdc, dec("21"));
    assert!(miss.why.contains("не исполнился"));
}

#[tokio::test]
async fn partial_fill_keeps_usdt_and_sends_only_rest() {
    let core = core().await;
    pair(&core);
    let m = mandate().market;
    let p = path(&m, "t2", "21", Some(ioc(&m, "21", "15", "14.85")));
    let plan = p.plan.clone();
    let b = returned(&core, &m, &plan, Ok(p), dec("0.99"), false)
        .await
        .unwrap();
    assert_eq!(b.credited, dec("14.85"));
    assert_eq!(b.miss.expect("остаток 6 — не пыль").usdc, dec("6"));
}

#[tokio::test]
async fn rounding_rest_below_step_is_dust_as_before() {
    let core = core().await;
    pair(&core);
    let m = mandate().market;
    // Исполнено всё, что помещается в шаг 1: остаток 0.4 — пыль, сделка закрывается как раньше.
    let mut p = path(&m, "t3", "21.4", None);
    p.conversion = Some(cash(&m, &ioc(&m, "21", "21", "20.79"), dec("21.4")).unwrap());
    let plan = p.plan.clone();
    let b = returned(&core, &m, &plan, Ok(p), dec("0.99"), false)
        .await
        .unwrap();
    assert!(b.miss.is_none());
    assert_eq!((b.credited, b.held), (dec("20.79"), dec("0.4")));
}

#[tokio::test]
async fn price_worse_than_limit_before_order_goes_to_manual() {
    let core = core().await;
    let m = mandate().market;
    let p = path(&m, "t4", "21", None);
    super::settlement_recovery::save(&core.inner.deps.db, &p, None)
        .await
        .unwrap();
    let e = format!("{PRICE_MISS}: лимит 0.99, по стакану на 21 X — до 0.98");
    assert!(price_miss(&e) && !price_miss("Недостаточно глубины спотовой конверсии"));
    let b = returned(&core, &m, &p.plan, Err(e), dec("0.99"), false)
        .await
        .unwrap();
    assert_eq!((b.credited, b.held), (Decimal::ZERO, dec("21")));
    assert!(b.miss.unwrap().why.contains("ордер не ставился"));
    // Прочий отказ пути — как раньше (повторы и ожидание у исполнителя).
    let other = returned(&core, &m, &p.plan, Err("сеть".into()), dec("0.99"), false).await;
    assert_eq!(other.err().as_deref(), Some("сеть"));
}

#[path = "settlement_imo_tests.rs"]
mod recorded_imo;
